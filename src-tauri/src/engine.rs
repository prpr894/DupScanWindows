use crate::{
    archive::{
        now_millis, PhaseState, ProgressArchive, SavedFile, SavedGroup, SavedJob, PROGRESS_MAGIC,
        PROGRESS_VERSION,
    },
    cache::{Cache, CacheWriter, Cached, SaveRecord},
    enumerate::{self, DirJob, EnumLive},
    hash, media,
    model::*,
    platform::{self, Access},
    similar::{self, CompareLive},
};
use rayon::{prelude::*, ThreadPool, ThreadPoolBuilder};
use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const DB_FLUSH_BATCH: usize = 128;

/// Process-local exact-byte deduplication for Stage::Fingerprint so identical
/// novel copies only pay text decoding and MinHash computation once.
struct TextDedupState {
    dup_sizes: HashSet<u64>,
    partial_seen: Mutex<HashSet<(u64, [u8; 32])>>,
    exact_fps: Mutex<HashMap<(u64, [u8; 32]), media::Fingerprint>>,
}

impl TextDedupState {
    fn fingerprint(
        &self,
        handle: &mut std::fs::File,
        size: u64,
        cached: &mut Cached,
        ctl: &Control,
    ) -> Result<media::Fingerprint, String> {
        // A validated digest from an exact scan can identify a previously
        // decoded copy without sampling or reading the same bytes again.
        if let Some(digest) = cached.full {
            if let Some(fp) = self.exact_fps.lock().unwrap().get(&(size, digest)).cloned() {
                return Ok(fp);
            }
        }
        let (digest, fp) = if size <= hash::SAMPLE as u64 {
            let mut bytes = vec![0; size as usize];
            handle.read_exact(&mut bytes).map_err(|e| e.to_string())?;
            ctl.add_read_bytes(size);
            let digest = *blake3::hash(&bytes).as_bytes();
            cached.partial = Some(digest);
            cached.full = Some(digest);
            if let Some(fp) = self.exact_fps.lock().unwrap().get(&(size, digest)).cloned() {
                return Ok(fp);
            }
            (digest, media::fingerprint_text_bytes(&bytes)?)
        } else {
            let partial = if let Some(p) = cached.partial {
                p
            } else {
                let p = hash::partial(handle, size)?;
                ctl.add_read_bytes(hash::SAMPLE as u64);
                cached.partial = Some(p);
                handle.rewind().map_err(|e| e.to_string())?;
                p
            };
            let first = self.partial_seen.lock().unwrap().insert((size, partial));
            // A sample collision alone never establishes byte equality.
            if !first && cached.full.is_none() {
                cached.full = Some(hash::full(handle, ctl, true)?);
                handle.rewind().map_err(|e| e.to_string())?;
            }
            if let Some(digest) = cached.full {
                if let Some(fp) = self.exact_fps.lock().unwrap().get(&(size, digest)).cloned() {
                    return Ok(fp);
                }
                (
                    digest,
                    media::fingerprint_text_stream(handle, ctl, false)?.0,
                )
            } else {
                let (fp, digest) = media::fingerprint_text_stream(handle, ctl, true)?;
                let digest = digest.ok_or("无法计算文本完整摘要")?;
                cached.full = Some(digest);
                (digest, fp)
            }
        };
        self.exact_fps
            .lock()
            .unwrap()
            .insert((size, digest), fp.clone());
        Ok(fp)
    }
}

#[derive(Clone)]
struct Job {
    file: FileItem,
    cached: Cached,
    dirty: bool,
    valid: bool,
}
impl Job {
    fn new(file: FileItem) -> Self {
        Self {
            file,
            cached: Cached::default(),
            dirty: false,
            valid: true,
        }
    }
    fn process(
        &mut self,
        stage: Stage,
        ffmpeg: Option<&Path>,
        text_dedup: Option<&TextDedupState>,
        ctl: &Control,
    ) -> Result<(), String> {
        ctl.check()?;
        let item = &mut self.file;
        self.dirty = false;
        if stage == Stage::Fingerprint && item.kind == Kind::Text && item.size > media::TEXT_LIMIT {
            return Err("文本超过 256 MiB 相似比对上限".into());
        }
        if stage == Stage::Full && self.cached.full.is_some() {
            // A small file was already read in full at L2. Count only actual DB reuse here.
            if item.size > hash::SAMPLE as u64 {
                ctl.add_cache_hits(1);
            }
            if item.kind == Kind::Image {
                if let Some(media::Fingerprint::Image { width, height, .. }) = &self.cached.media {
                    item.width = *width;
                    item.height = *height;
                }
            }
            item.full = self.cached.full;
            return Ok(());
        }
        let path = Path::new(&item.path);
        // Fast path for cache hits: validate file identity via attribute-only handle
        // to avoid triggering GENERIC_READ content scanning on Windows minifilters.
        let has_hit = (stage == Stage::Partial && self.cached.partial.is_some())
            || (stage == Stage::Fingerprint && self.cached.media.is_some());
        if has_hit {
            let meta_handle = platform::open_access(path, Access::MetaOnly)?;
            let stamp = platform::stamp(&meta_handle, item.size, item.stamp.mtime)?;
            if stamp.identity == self.cached.identity {
                item.stamp = stamp;
                ctl.add_cache_hits(1);
                if stage == Stage::Fingerprint {
                    if let Some(media::Fingerprint::Image { width, height, .. }) =
                        &self.cached.media
                    {
                        item.width = *width;
                        item.height = *height;
                    }
                }
                return Ok(());
            }
            // Identity mismatch (e.g. replaced file with rolled-back mtime): drop stale cache
            // and fall through to reopen with read access.
            self.cached = Cached {
                identity: stamp.identity.clone(),
                ..Default::default()
            };
        }

        let access = if stage == Stage::Partial {
            Access::Random
        } else {
            Access::Sequential
        };
        let mut handle = platform::open_access(path, access)?;
        let stamp = platform::stamp(&handle, item.size, item.stamp.mtime)?;
        if stage == Stage::Full && stamp != item.stamp {
            return Err("采样后文件发生变化".into());
        }
        if stamp.identity != self.cached.identity {
            self.cached = Cached {
                identity: stamp.identity.clone(),
                ..Default::default()
            };
        }
        item.stamp = stamp;
        match stage {
            Stage::Partial => {
                self.cached.partial = Some(hash::partial(&mut handle, item.size)?);
                ctl.add_read_bytes(item.size.min(hash::SAMPLE as u64));
                if item.size <= hash::SAMPLE as u64 {
                    self.cached.full = self.cached.partial;
                }
                self.dirty = true;
            }
            Stage::Full => {
                let is_image = item.kind == Kind::Image;
                let mut dims = (0_u32, 0_u32);
                self.cached.full = Some(hash::full_inspect(&mut handle, ctl, true, |first| {
                    if is_image {
                        dims = media::dimensions_from_bytes(first);
                    }
                })?);
                if is_image && dims == (0, 0) && handle.seek(SeekFrom::Start(0)).is_ok() {
                    dims = media::dimensions(&mut handle);
                }
                if is_image {
                    (item.width, item.height) = dims;
                }
                item.full = self.cached.full;
                self.dirty = true;
            }
            Stage::Fingerprint => {
                let dedup = text_dedup
                    .filter(|d| item.kind == Kind::Text && d.dup_sizes.contains(&item.size));
                self.cached.media = Some(if let Some(dedup) = dedup {
                    dedup.fingerprint(&mut handle, item.size, &mut self.cached, ctl)?
                } else {
                    let fp = media::fingerprint(&mut handle, item, ffmpeg, ctl)?;
                    if item.kind == Kind::Image {
                        ctl.add_read_bytes(item.size);
                    }
                    fp
                });
                self.dirty = true;
                if let Some(media::Fingerprint::Image { width, height, .. }) = &self.cached.media {
                    item.width = *width;
                    item.height = *height;
                }
            }
            _ => unreachable!(),
        }
        if self.dirty && platform::stamp(&handle, item.size, item.stamp.mtime)? != item.stamp {
            return Err("读取期间文件发生变化".into());
        }
        Ok(())
    }
}

struct JobSlot {
    job: Job,
    done: bool,
}

type Slots = Arc<Vec<Mutex<JobSlot>>>;
type SharedComparison = Arc<Mutex<CompareLive>>;

enum LivePhase {
    Idle,
    Restoring(Arc<ProgressArchive>),
    Preparing,
    Enumerate(Arc<Mutex<EnumLive>>),
    Size(Vec<FileItem>),
    Jobs(Slots),
    Compare {
        entries: Arc<Vec<similar::Entry>>,
        live: SharedComparison,
    },
}

struct HubInner {
    options: Options,
    disk: Disk,
    workers: usize,
    warnings: Vec<String>,
    stages: Vec<StageStats>,
    start: StageStart,
    phase: LivePhase,
}

/// Lock order is strictly Control.state -> CheckpointHub.inner -> phase-local
/// mutexes. Never wait for pause/resume with another mutex held.
pub struct CheckpointHub {
    inner: Mutex<HubInner>,
}
impl CheckpointHub {
    pub fn new(options: Options) -> Self {
        Self {
            inner: Mutex::new(HubInner {
                options,
                disk: Disk::Auto,
                workers: 1,
                warnings: Vec::new(),
                stages: Vec::new(),
                start: StageStart::default(),
                phase: LivePhase::Preparing,
            }),
        }
    }

    pub fn from_archive(archive: &ProgressArchive) -> Self {
        // A save may arrive before the background worker has even started.
        Self::new(archive.options.clone())
    }

    fn set_warnings(&self, warnings: &[String]) {
        self.inner.lock().unwrap().warnings = warnings.to_vec();
    }

    fn set_phase(&self, phase: LivePhase) {
        self.inner.lock().unwrap().phase = phase;
    }

    pub fn capture(&self, control: &Control) -> Result<ProgressArchive, String> {
        control.with_paused_state(|progress, issues, elapsed| {
            let g = self.inner.lock().unwrap();
            let phase = match &g.phase {
                LivePhase::Idle => return Err("当前阶段暂不支持保存进度，请稍后重试".into()),
                LivePhase::Restoring(archive) => {
                    // Re-saving an already paused archive is possible even during
                    // validation, before the working data has been unpacked.
                    let mut saved = archive.as_ref().clone();
                    saved.options = g.options.clone();
                    saved.saved_at = now_millis();
                    return Ok(Some(saved));
                }
                LivePhase::Preparing => return Ok(None),
                LivePhase::Enumerate(live) => {
                    let lg = live.lock().unwrap();
                    if lg.drained {
                        return Ok(None);
                    }
                    PhaseState::Enumerate {
                        pending_dirs: lg.pending_paths(),
                        files: lg.files.iter().map(SavedFile::from).collect(),
                    }
                }
                LivePhase::Size(files) => PhaseState::Size {
                    files: files.iter().map(SavedFile::from).collect(),
                },
                LivePhase::Jobs(slots) => {
                    let jobs = slots
                        .iter()
                        .map(|s| {
                            let sg = s.lock().unwrap();
                            SavedJob {
                                file: SavedFile::from(&sg.job.file),
                                cached: sg.job.cached.clone(),
                                done: sg.done,
                                valid: sg.job.valid,
                            }
                        })
                        .collect();
                    match progress.stage {
                        Stage::Partial => PhaseState::Partial { jobs },
                        Stage::Full => PhaseState::Full { jobs },
                        Stage::Fingerprint => PhaseState::Fingerprint { jobs },
                        _ => return Err("任务阶段已变化，请重试".into()),
                    }
                }
                LivePhase::Compare { entries, live } => {
                    let lg = live.lock().unwrap();
                    PhaseState::Compare {
                        entries: entries
                            .iter()
                            .map(|(f, fp)| (SavedFile::from(f), fp.clone()))
                            .collect(),
                        cursor: lg.cursor,
                        groups: lg.groups.iter().map(SavedGroup::from).collect(),
                    }
                }
            };
            Ok(Some(ProgressArchive {
                magic: PROGRESS_MAGIC.into(),
                version: PROGRESS_VERSION,
                saved_at: now_millis(),
                options: g.options.clone(),
                disk: g.disk,
                workers: g.workers,
                progress: progress.clone(),
                stages: g.stages.clone(),
                stage_elapsed_ms: elapsed.saturating_sub(g.start.at).as_millis() as u64,
                stage_start_hits: g.start.hits,
                stage_start_read_bytes: g.start.read_bytes,
                warnings: g.warnings.clone(),
                issues: issues.to_vec(),
                phase,
            }))
        })
    }
}
struct DirtyBatch<'a> {
    writer: Option<&'a CacheWriter>,
    records: Vec<SaveRecord>,
}
impl DirtyBatch<'_> {
    fn push(&mut self, record: SaveRecord) {
        if let Some(w) = self.writer {
            self.records.push(record);
            if self.records.len() >= DB_FLUSH_BATCH {
                w.send(std::mem::take(&mut self.records));
            }
        }
    }
}
impl Drop for DirtyBatch<'_> {
    fn drop(&mut self) {
        if let Some(w) = self.writer {
            if !self.records.is_empty() {
                w.send(std::mem::take(&mut self.records));
            }
        }
    }
}

enum Matches {
    Exact(Vec<Group>),
    Similar(SharedComparison),
}

struct Pipeline<'a> {
    control: &'a Control,
    pool: ThreadPool,
    auto_workers: bool,
    db_path: &'a Path,
    disk: Disk,
    stages: Vec<StageStats>,
    db: Option<Cache>,
    writer: Option<CacheWriter>,
    ffmpeg: Option<&'a Path>,
    warnings: Vec<String>,
    hub: Option<&'a CheckpointHub>,
}

impl Pipeline<'_> {
    /// Keep the previous immutable phase available until the new one is
    /// ready, publish while holding the control gate, free it after unlocking.
    fn begin(
        &self,
        stage: Stage,
        total: usize,
        resumed: Option<StageStart>,
        make_phase: impl FnOnce() -> LivePhase,
    ) -> Timer {
        let mut phase = self.hub.map(|_| make_phase());
        let timer = self.control.begin_stage(stage, total, resumed, |start| {
            if let (Some(hub), Some(next)) = (self.hub, phase.take()) {
                let mut g = hub.inner.lock().unwrap();
                g.start = start;
                g.workers = self.pool.current_num_threads();
                g.disk = self.disk;
                g.warnings.clone_from(&self.warnings);
                g.stages.clone_from(&self.stages);
                phase = Some(std::mem::replace(&mut g.phase, next));
            }
        });
        drop(phase);
        timer
    }

    fn open_cache(&mut self) {
        match Cache::open(self.db_path) {
            Ok(db) => self.db = Some(db),
            Err(e) => self.disable_cache(e),
        }
    }

    fn disable_cache(&mut self, e: rusqlite::Error) {
        self.db = None;
        self.writer = None;
        self.warnings
            .push(format!("缓存不可用，本次将直接读取文件 · {e}"));
        if let Some(hub) = self.hub {
            hub.set_warnings(&self.warnings);
        }
    }
    fn start_writer(&mut self) {
        if self.writer.is_none() {
            if let Some(db) = self.db.take() {
                self.writer = Some(CacheWriter::start(db));
            }
        }
    }
    fn finish_cache(&mut self) {
        self.db = None;
        if let Some(w) = self.writer.take() {
            if let Some(e) = w.finish() {
                self.warnings
                    .push(format!("缓存不可用，本次将直接读取文件 · {e}"));
                if let Some(hub) = self.hub {
                    hub.set_warnings(&self.warnings);
                }
            }
        }
    }
    fn process_slots(
        &mut self,
        stage: Stage,
        slots: &Slots,
        text_dedup: Option<&TextDedupState>,
        accept: impl Fn(&Job, &mut Progress) + Sync,
    ) -> Result<(), String> {
        let ctl = self.control;
        let ffmpeg = self.ffmpeg;
        ctl.check()?;
        let mut pending: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (!s.lock().unwrap().done).then_some(i))
            .collect();

        if stage != Stage::Full {
            if let Some(db) = self.db.take() {
                // A cached result belongs to a pending job only after its
                // file identity has been rechecked by a worker.
                let items = pending
                    .iter()
                    .map(|&i| slots[i].lock().unwrap().job.file.clone());
                match db.lookup_batch(items, ctl)? {
                    Ok(found) => {
                        for (&idx, cached) in pending.iter().zip(found) {
                            slots[idx].lock().unwrap().job.cached = cached;
                        }
                        self.writer = Some(CacheWriter::start(db));
                    }
                    Err(e) => self.disable_cache(e),
                }
            }
        }
        self.start_writer();

        if stage == Stage::Full && self.pool.current_num_threads() > 1 {
            // Look up each key once: never acquire two slot locks at once.
            pending.sort_by_cached_key(|&idx| {
                let slot = slots[idx].lock().unwrap();
                (
                    slot.job.cached.full.is_none(),
                    std::cmp::Reverse(slot.job.file.size),
                )
            });
        }

        let writer = self.writer.as_ref();
        let run_slot = |batch: &mut DirtyBatch<'_>, idx: usize| {
            if ctl.cancelled() {
                return;
            }
            let mut j = slots[idx].lock().unwrap().job.clone();
            if let Err(e) = j.process(stage, ffmpeg, text_dedup, ctl) {
                j.valid = false;
                if e.starts_with("硬链接") {
                    ctl.add_skipped(1);
                } else if !ctl.cancelled() {
                    ctl.issue(&j.file.path, e);
                }
            } else if stage == Stage::Full
                && j.file.kind == Kind::Image
                && j.file.width == 0
                && j.file.height == 0
                && !ctl.cancelled()
            {
                if let Ok(mut f) =
                    platform::open_access(Path::new(&j.file.path), Access::Sequential)
                {
                    (j.file.width, j.file.height) = media::dimensions(&mut f);
                }
            }
            // Prepare the SQLite record outside the control lock. Move the
            // result into its slot and never publish half-completed work.
            let record = (writer.is_some() && j.valid && j.dirty).then(|| SaveRecord {
                path: j.file.path.clone(),
                size: j.file.size,
                mtime: j.file.stamp.mtime,
                cached: j.cached.clone(),
            });
            if ctl
                .commit(|p| {
                    if j.valid {
                        accept(&j, p);
                    }
                    p.done += 1;
                    *slots[idx].lock().unwrap() = JobSlot { job: j, done: true };
                })
                .is_ok()
            {
                if let Some(record) = record {
                    batch.push(record);
                }
            }
        };

        if self.pool.current_num_threads() == 1 {
            let mut batch = DirtyBatch {
                writer,
                records: Vec::with_capacity(DB_FLUSH_BATCH),
            };
            for idx in pending {
                if ctl.cancelled() {
                    break;
                }
                run_slot(&mut batch, idx);
            }
        } else {
            self.pool.install(|| {
                pending.par_iter().for_each_init(
                    || DirtyBatch {
                        writer,
                        records: Vec::with_capacity(DB_FLUSH_BATCH),
                    },
                    |batch, &idx| run_slot(batch, idx),
                );
            });
        }
        ctl.check()
    }

    fn finish_full_stage(
        &mut self,
        slots: Slots,
        resumed: Option<StageStart>,
    ) -> Result<Matches, String> {
        let ctl = self.control;
        let timer = self.begin(Stage::Full, slots.len(), resumed, || {
            LivePhase::Jobs(slots.clone())
        });
        let mut counts = HashMap::new();
        if resumed.is_some() {
            for slot in slots.iter() {
                ctl.allow_partial(ctl.check())?;
                let sg = slot.lock().unwrap();
                if sg.done && sg.job.valid && sg.job.file.full.is_some() {
                    *counts
                        .entry((sg.job.file.size, sg.job.file.full))
                        .or_insert(0_usize) += 1;
                }
            }
        }
        let by_hash = Mutex::new(counts);
        let completed = self.process_slots(Stage::Full, &slots, None, |j, p| {
            let mut by_hash = by_hash.lock().unwrap();
            let count = by_hash.entry((j.file.size, j.file.full)).or_insert(0_usize);
            *count += 1;
            if *count > 1 {
                p.groups += u64::from(*count == 2);
                p.savings += j.file.size;
            }
        });
        ctl.allow_partial(completed)?;
        let mut groups = collect_confirmed(&slots, by_hash.into_inner().unwrap(), || {
            if ctl.keeping() {
                Ok(())
            } else {
                ctl.allow_partial(ctl.check())
            }
        })?;
        self.stages
            .push(timer.finish(ctl, groups.iter().map(|g| g.files.len()).sum()));
        groups.sort_unstable_by(|a, b| {
            b.savings
                .cmp(&a.savings)
                .then_with(|| a.files[0].path.cmp(&b.files[0].path))
        });
        for (id, g) in groups.iter_mut().enumerate() {
            g.id = id as u32;
        }
        Ok(Matches::Exact(groups))
    }

    fn exact_size(
        &mut self,
        mut files: Vec<FileItem>,
        resumed: Option<StageStart>,
    ) -> Result<Matches, String> {
        let ctl = self.control;
        let timer = self.begin(Stage::Size, files.len(), resumed, || {
            LivePhase::Size(files.clone())
        });
        retain_collisions(&mut files, |f| f.size, ctl)?;
        ctl.update(|p| p.done = p.total);
        self.stages.push(timer.finish(ctl, files.len()));
        self.exact_partial(new_slots(files.into_iter().map(Job::new)), None)
    }

    fn exact_partial(
        &mut self,
        slots: Slots,
        resumed: Option<StageStart>,
    ) -> Result<Matches, String> {
        let ctl = self.control;
        let timer = self.begin(Stage::Partial, slots.len(), resumed, || {
            LivePhase::Jobs(slots.clone())
        });
        self.process_slots(Stage::Partial, &slots, None, |_, _| {})?;
        let mut jobs: Vec<_> = completed_jobs(&slots).collect();
        drop(slots);
        retain_collisions(&mut jobs, |j| (j.file.size, j.cached.partial), ctl)?;
        self.stages.push(timer.finish(ctl, jobs.len()));
        self.finish_full_stage(new_slots(jobs.into_iter()), None)
    }

    fn fingerprint(
        &mut self,
        slots: Slots,
        resumed: Option<StageStart>,
        threshold: u8,
    ) -> Result<Matches, String> {
        let ctl = self.control;
        let timer = self.begin(Stage::Fingerprint, slots.len(), resumed, || {
            LivePhase::Jobs(slots.clone())
        });
        let mut size_counts = HashMap::<u64, usize>::new();
        for s in slots.iter() {
            let sg = s.lock().unwrap();
            if !sg.done && sg.job.valid && sg.job.file.kind == Kind::Text {
                *size_counts.entry(sg.job.file.size).or_insert(0) += 1;
            }
        }
        let dup_sizes: HashSet<u64> = size_counts
            .into_iter()
            .filter_map(|(size, count)| (count > 1).then_some(size))
            .collect();
        let text_dedup = (!dup_sizes.is_empty()).then(|| TextDedupState {
            dup_sizes,
            partial_seen: Mutex::new(HashSet::new()),
            exact_fps: Mutex::new(HashMap::new()),
        });
        self.process_slots(Stage::Fingerprint, &slots, text_dedup.as_ref(), |_, _| {})?;
        // Release duplicate fingerprints before building the full comparison index.
        drop(text_dedup);
        let mut entries: Vec<_> = completed_jobs(&slots)
            .filter_map(|j| Some((j.file, j.cached.media?)))
            .collect();
        drop(slots);
        self.stages.push(timer.finish(ctl, entries.len()));
        entries.sort_unstable_by(|a, b| a.0.path.cmp(&b.0.path));
        self.compare(entries, CompareLive::default(), None, threshold)
    }

    fn compare(
        &mut self,
        entries: Vec<similar::Entry>,
        state: CompareLive,
        resumed: Option<StageStart>,
        threshold: u8,
    ) -> Result<Matches, String> {
        let ctl = self.control;
        let live = Arc::new(Mutex::new(state));
        let entries = Arc::new(entries);
        let timer = self.begin(Stage::Compare, entries.len(), resumed, || {
            LivePhase::Compare {
                entries: entries.clone(),
                live: live.clone(),
            }
        });
        let has_text = entries.iter().any(|(f, _)| f.kind == Kind::Text);
        // Decouple CPU-bound compare scoring from HDD sequential I/O when workers is auto.
        let cpu_pool = (self.pool.current_num_threads() == 1 && self.auto_workers && has_text)
            .then(|| {
                let n = std::thread::available_parallelism()
                    .map_or(4, usize::from)
                    .clamp(2, 8);
                build_pool(n).ok()
            })
            .flatten();
        let compare_pool = cpu_pool.as_ref().unwrap_or(&self.pool);
        ctl.allow_partial(similar::compare_from(
            &entries,
            threshold,
            ctl,
            &live,
            Some(compare_pool),
            self.disk,
        ))?;
        let count = live
            .lock()
            .unwrap()
            .groups
            .iter()
            .map(|g| g.files.len())
            .sum();
        self.stages.push(timer.finish(ctl, count));
        Ok(Matches::Similar(live))
    }

    fn enumerate(
        &mut self,
        options: &Options,
        roots: &[PathBuf],
        queue: Vec<DirJob>,
        files: Vec<FileItem>,
        resumed: Option<StageStart>,
    ) -> Result<Matches, String> {
        let live = Arc::new(Mutex::new(EnumLive::new(queue, files)));
        let timer = self.begin(Stage::Enumerate, 0, resumed, || {
            LivePhase::Enumerate(live.clone())
        });
        self.control.check()?;
        let files = enumerate::collect_with_checkpoint(
            roots,
            options,
            self.control,
            self.db_path,
            self.ffmpeg.is_some(),
            &self.pool,
            Some(&live),
        )?;
        // A drained enumeration is a transition. Finish publishing the next
        // phase before any further cooperative pause checks.
        if options.mode == Mode::Similar
            && self.pool.current_num_threads() > 4
            && files
                .iter()
                .any(|f| matches!(f.kind, Kind::Image | Kind::Video))
        {
            self.pool = build_pool(4)?;
        }
        self.stages.push(timer.finish(self.control, files.len()));
        self.open_cache();
        match options.mode {
            Mode::Exact => self.exact_size(files, None),
            Mode::Similar => self.fingerprint(
                new_slots(files.into_iter().map(Job::new)),
                None,
                options.threshold,
            ),
        }
    }

    fn finish(mut self, mode: Mode, matches: Matches) -> Result<Report, String> {
        // Keep the last consistent snapshot available until the cancellation
        // gate has resolved, even during cache flushing and result sorting.
        self.finish_cache();
        let ctl = self.control;
        ctl.allow_partial(ctl.commit(|p| {
            p.stage = Stage::Done;
            p.done = p.total;
        }))?;
        if let Some(hub) = self.hub {
            hub.set_phase(LivePhase::Idle);
        }
        let groups = match matches {
            Matches::Exact(groups) => groups,
            Matches::Similar(live) => std::mem::take(&mut live.lock().unwrap().groups),
        };
        let progress = ctl.snapshot();
        if progress.groups != groups.len() as u64
            || progress.savings != groups.iter().map(|g| g.savings).sum::<u64>()
        {
            return Err("扫描结果与进度不一致，请重新扫描".into());
        }
        Ok(Report {
            mode,
            partial: ctl.keeping(),
            disk: self.disk,
            workers: self.pool.current_num_threads(),
            progress,
            stages: self.stages,
            warnings: self.warnings,
            issues: ctl.issues(),
            groups,
        })
    }
}

type DigestKey = (u64, Option<[u8; 32]>);

fn collect_confirmed(
    slots: &Slots,
    by_hash: HashMap<DigestKey, usize>,
    mut check: impl FnMut() -> Result<(), String>,
) -> Result<Vec<Group>, String> {
    let mut results: HashMap<_, Vec<FileItem>> = HashMap::new();
    // Full hashes already reside in the slots. Only copy confirmed
    // duplicates, and never wait on pause while a slot is locked.
    for slot in slots.iter() {
        check()?;
        let sg = slot.lock().unwrap();
        let item = &sg.job.file;
        if sg.done && sg.job.valid && item.full.is_some() {
            let key = (item.size, item.full);
            if by_hash.get(&key).copied().unwrap_or(0) >= 2 {
                results.entry(key).or_default().push(item.clone());
            }
        }
    }
    Ok(results
        .into_values()
        .map(|mut files| {
            files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
            Group::new(0, files, 100.)
        })
        .collect())
}

fn new_slots(jobs: impl Iterator<Item = Job>) -> Slots {
    Arc::new(
        jobs.map(|job| Mutex::new(JobSlot { job, done: false }))
            .collect(),
    )
}

fn completed_jobs(slots: &Slots) -> impl Iterator<Item = Job> + '_ {
    slots.iter().filter_map(|s| {
        let sg = s.lock().unwrap();
        (sg.done && sg.job.valid).then(|| sg.job.clone())
    })
}
fn retain_collisions<T, K: Eq + Hash>(
    entries: &mut Vec<T>,
    key: impl Fn(&T) -> K,
    ctl: &Control,
) -> Result<(), String> {
    let mut counts = HashMap::new();
    for e in entries.iter() {
        ctl.check()?;
        *counts.entry(key(e)).or_insert(0_usize) += 1;
    }
    entries.retain(|e| counts[&key(e)] > 1);
    ctl.check()
}

fn build_pool(workers: usize) -> Result<ThreadPool, String> {
    ThreadPoolBuilder::new()
        .num_threads(workers)
        .thread_name(|i| format!("dupscan-io-{i}"))
        .build()
        .map_err(|e| e.to_string())
}

fn slots_from_saved(saved: Vec<SavedJob>) -> Slots {
    Arc::new(
        saved
            .into_iter()
            .map(|sj| {
                Mutex::new(JobSlot {
                    job: Job {
                        file: sj.file.into(),
                        cached: sj.cached,
                        dirty: false,
                        valid: sj.valid,
                    },
                    done: sj.done,
                })
            })
            .collect(),
    )
}

/// Only explicit roots are traversed. The caller chooses where the local cache lives.
pub fn scan(
    options: &Options,
    db_path: &Path,
    ffmpeg: Option<&Path>,
    control: &Control,
) -> Result<Report, String> {
    scan_with_hub(options, db_path, ffmpeg, control, None)
}

pub fn scan_with_hub(
    options: &Options,
    db_path: &Path,
    ffmpeg: Option<&Path>,
    control: &Control,
    hub: Option<&CheckpointHub>,
) -> Result<Report, String> {
    options.validate()?;
    control.check_cancelled()?;
    let roots = enumerate::roots(options, control)?;
    let (disk, workers) = platform::concurrency(options, &roots);
    let mut warnings = vec![];
    if options.mode == Mode::Similar && options.kinds.contains(&Kind::Video) && ffmpeg.is_none() {
        warnings.push("未检测到 FFmpeg，已跳过视频。请将 ffmpeg.exe 加入 PATH 后重启应用。".into());
    }

    let mut pipeline = Pipeline {
        control,
        pool: build_pool(workers)?,
        auto_workers: options.workers == 0,
        disk,
        db_path,
        stages: vec![],
        db: None,
        writer: None,
        ffmpeg,
        warnings,
        hub,
    };
    let queue = enumerate::initial_jobs(&roots, options, control)?
        .into_iter()
        .rev()
        .collect();
    let groups = pipeline.enumerate(options, &roots, queue, Vec::new(), None)?;
    pipeline.finish(options.mode, groups)
}

pub fn resume_scan(
    archive: ProgressArchive,
    db_path: &Path,
    ffmpeg: Option<&Path>,
    control: &Control,
) -> Result<Report, String> {
    let hub = CheckpointHub::from_archive(&archive);
    resume_scan_with_hub(archive, db_path, ffmpeg, control, Some(&hub))
}

pub fn resume_scan_with_hub(
    archive: ProgressArchive,
    db_path: &Path,
    ffmpeg: Option<&Path>,
    control: &Control,
    hub: Option<&CheckpointHub>,
) -> Result<Report, String> {
    crate::archive::validate_progress(&archive)?;
    let stored = Arc::new(archive);
    if let Some(hub) = hub {
        control.publish_checkpoint(|| hub.set_phase(LivePhase::Restoring(stored.clone())));
    }
    // A loaded task is initially paused. Even "keep" directly from this
    // state must pass scope and freshness checks before exposing the group.
    control.allow_partial(control.check())?;
    verify_checkpoint(&stored, db_path, control)?;
    let pool = build_pool(stored.workers)?;
    let roots = if matches!(&stored.phase, PhaseState::Enumerate { .. }) {
        enumerate::roots(&stored.options, control)?
    } else {
        Vec::new()
    };
    if let Some(hub) = hub {
        hub.set_phase(LivePhase::Preparing);
    }
    // No pause gates between consuming the saved queue and publishing the
    // corresponding live phase. Capture waits for publication in this window.
    let archive = Arc::unwrap_or_clone(stored);
    let options = archive.options;
    let mut pipeline = Pipeline {
        control,
        pool,
        auto_workers: options.workers == 0,
        disk: archive.disk,
        db_path,
        stages: archive.stages,
        db: None,
        writer: None,
        ffmpeg,
        warnings: archive.warnings,
        hub,
    };
    let resumed = Some(StageStart {
        at: Duration::from_millis(
            archive
                .progress
                .elapsed_ms
                .saturating_sub(archive.stage_elapsed_ms),
        ),
        hits: archive.stage_start_hits,
        read_bytes: archive.stage_start_read_bytes,
    });
    if !matches!(&archive.phase, PhaseState::Enumerate { .. }) {
        pipeline.open_cache();
    }

    let groups = match archive.phase {
        PhaseState::Enumerate {
            pending_dirs,
            files,
        } => {
            let queue = pending_dirs
                .into_iter()
                .map(enumerate::dir_job_from_fs)
                .collect();
            let files = files.into_iter().map(FileItem::from).collect();
            pipeline.enumerate(&options, &roots, queue, files, resumed)?
        }
        PhaseState::Size { files } => {
            pipeline.exact_size(files.into_iter().map(FileItem::from).collect(), resumed)?
        }
        PhaseState::Partial { jobs } => pipeline.exact_partial(slots_from_saved(jobs), resumed)?,
        PhaseState::Full { jobs } => pipeline.finish_full_stage(slots_from_saved(jobs), resumed)?,
        PhaseState::Fingerprint { jobs } => {
            pipeline.fingerprint(slots_from_saved(jobs), resumed, options.threshold)?
        }
        PhaseState::Compare {
            entries,
            cursor,
            groups,
        } => {
            let entries = entries
                .into_iter()
                .map(|(f, fp)| (FileItem::from(f), fp))
                .collect();
            let state = CompareLive {
                cursor,
                groups: groups.into_iter().map(Group::from).collect(),
            };
            pipeline.compare(entries, state, resumed, options.threshold)?
        }
    };
    pipeline.finish(options.mode, groups)
}

fn verify_checkpoint(
    archive: &ProgressArchive,
    db_path: &Path,
    control: &Control,
) -> Result<(), String> {
    let verify = |file: &SavedFile| -> Result<(), String> {
        control.allow_partial(control.check())?;
        // Before a file has its first valid stamp it is still just a
        // candidate. Its normal read will check attributes and hard links.
        if file.stamp.identity.is_empty() {
            return Ok(());
        }
        let actual = platform::open_access(Path::new(&file.path), Access::MetaOnly)
            .and_then(|f| platform::stamp(&f, file.size, file.stamp.mtime));
        if actual.as_ref().ok() != Some(&file.stamp) {
            return Err(format!(
                "进度中的文件已变更、丢失或无法读取，请重新扫描 · {}",
                file.path
            ));
        }
        Ok(())
    };
    let options = &archive.options;
    match &archive.phase {
        PhaseState::Enumerate {
            pending_dirs,
            files,
        } => enumerate::validate_resume_paths(
            options,
            db_path,
            pending_dirs,
            files.iter().map(|f| f.path.as_str()),
            control,
        ),
        PhaseState::Size { files } => enumerate::validate_resume_paths(
            options,
            db_path,
            &[],
            files.iter().map(|f| f.path.as_str()),
            control,
        ),
        PhaseState::Partial { jobs }
        | PhaseState::Fingerprint { jobs }
        | PhaseState::Full { jobs } => {
            enumerate::validate_resume_paths(
                options,
                db_path,
                &[],
                jobs.iter().map(|j| j.file.path.as_str()),
                control,
            )?;
            // Every Full slot, including pending cache hits, carries a stamp
            // from Partial. Completed slots can also already be in a group.
            jobs.iter()
                .filter(|j| j.valid)
                .try_for_each(|j| verify(&j.file))
        }
        PhaseState::Compare { entries, .. } => {
            enumerate::validate_resume_paths(
                options,
                db_path,
                &[],
                entries.iter().map(|(f, _)| f.path.as_str()),
                control,
            )?;
            entries.iter().try_for_each(|(f, _)| verify(f))
        }
    }
}

#[cfg(test)]
#[test]
fn pause_and_capture_during_full_finalization_allows_resume_and_cancel() {
    use std::{sync::mpsc, thread};

    const TIMEOUT: Duration = Duration::from_secs(10);
    for cancel in [false, true] {
        let digest = Some([7; 32]);
        let slots = new_slots((0..2).map(|id| {
            Job::new(FileItem {
                id,
                path: format!("synthetic-{id}.bin"),
                size: 7,
                modified: 0,
                kind: Kind::Other,
                width: 0,
                height: 0,
                similarity: 100.,
                stamp: Stamp::default(),
                full: digest,
            })
        }));
        for s in slots.iter() {
            s.lock().unwrap().done = true;
        }
        let hub = CheckpointHub::new(Options::default());
        let ctl = Arc::new(Control::default());
        ctl.begin_stage(Stage::Full, slots.len(), None, |_| {
            hub.set_phase(LivePhase::Jobs(slots.clone()));
        });
        ctl.update(|p| {
            p.done = p.total;
            p.groups = 1;
            p.savings = 7;
        });

        // Stop inside the final collection loop, with done == total. Saving
        // must be able to lock every slot before sending resume or cancel.
        let (at_gate, ready) = mpsc::sync_channel(0);
        let (finished, result) = mpsc::channel();
        let worker_ctl = ctl.clone();
        let worker = thread::spawn(move || {
            let mut first = true;
            let groups = collect_confirmed(&slots, HashMap::from([((7, digest), 2)]), || {
                if first {
                    first = false;
                    worker_ctl.set_paused(true);
                    at_gate.send(()).unwrap();
                }
                worker_ctl.check()
            });
            finished.send(groups).unwrap();
        });
        ready.recv_timeout(TIMEOUT).unwrap();
        let (saved, checkpoint) = mpsc::channel();
        let saver = thread::spawn(move || {
            let archive = hub.capture(&ctl).unwrap();
            if cancel {
                ctl.cancel();
            } else {
                ctl.set_paused(false);
            }
            saved.send(archive).unwrap();
        });
        let archive = checkpoint.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(archive.progress.done, 2);
        let PhaseState::Full { jobs } = archive.phase else {
            panic!("expected full-hash checkpoint");
        };
        assert_eq!(jobs.iter().filter(|job| job.done).count(), 2);
        let groups = result.recv_timeout(TIMEOUT).unwrap();
        if cancel {
            assert_eq!(groups.unwrap_err(), CANCELLED);
        } else {
            assert_eq!(groups.unwrap()[0].files.len(), 2);
        }
        worker.join().unwrap();
        saver.join().unwrap();
    }
}

use crate::{
    cache::Cached,
    media::Fingerprint,
    model::{
        Disk, FileItem, Group, Kind, Mode, Options, Progress, Report, Stage, StageStats, Stamp,
    },
    platform,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const RESULT_MAGIC: &str = "dupscan-result";
pub const PROGRESS_MAGIC: &str = "dupscan-progress";
const RESULT_VERSION: u32 = 1;
pub const PROGRESS_VERSION: u32 = 2;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedFile {
    pub id: u32,
    pub path: String,
    pub size: u64,
    pub modified: i64,
    pub kind: Kind,
    pub width: u32,
    pub height: u32,
    pub similarity: f64,
    pub stamp: Stamp,
    pub full: Option<[u8; 32]>,
}
impl From<&FileItem> for SavedFile {
    fn from(f: &FileItem) -> Self {
        Self {
            id: f.id,
            path: f.path.clone(),
            size: f.size,
            modified: f.modified,
            kind: f.kind,
            width: f.width,
            height: f.height,
            similarity: f.similarity,
            stamp: f.stamp.clone(),
            full: f.full,
        }
    }
}
impl From<SavedFile> for FileItem {
    fn from(f: SavedFile) -> Self {
        Self {
            id: f.id,
            path: f.path,
            size: f.size,
            modified: f.modified,
            kind: f.kind,
            width: f.width,
            height: f.height,
            similarity: f.similarity,
            stamp: f.stamp,
            full: f.full,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedGroup {
    pub id: u32,
    pub kind: Kind,
    pub score: f64,
    pub savings: u64,
    pub files: Vec<SavedFile>,
}
impl From<&Group> for SavedGroup {
    fn from(g: &Group) -> Self {
        Self {
            id: g.id,
            kind: g.kind,
            score: g.score,
            savings: g.savings,
            files: g.files.iter().map(SavedFile::from).collect(),
        }
    }
}
impl From<SavedGroup> for Group {
    fn from(g: SavedGroup) -> Self {
        Self {
            id: g.id,
            kind: g.kind,
            score: g.score,
            savings: g.savings,
            files: g.files.into_iter().map(FileItem::from).collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedReport {
    pub mode: Mode,
    pub partial: bool,
    pub disk: Disk,
    pub workers: usize,
    pub progress: Progress,
    pub stages: Vec<StageStats>,
    pub warnings: Vec<String>,
    pub issues: Vec<String>,
    pub groups: Vec<SavedGroup>,
}
impl From<&Report> for SavedReport {
    fn from(r: &Report) -> Self {
        Self {
            mode: r.mode,
            partial: r.partial,
            disk: r.disk,
            workers: r.workers,
            progress: r.progress.clone(),
            stages: r.stages.clone(),
            warnings: r.warnings.clone(),
            issues: r.issues.clone(),
            groups: r.groups.iter().map(SavedGroup::from).collect(),
        }
    }
}
impl From<SavedReport> for Report {
    fn from(r: SavedReport) -> Self {
        Self {
            mode: r.mode,
            partial: r.partial,
            disk: r.disk,
            workers: r.workers,
            progress: r.progress,
            stages: r.stages,
            warnings: r.warnings,
            issues: r.issues,
            groups: r.groups.into_iter().map(Group::from).collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedJob {
    pub file: SavedFile,
    pub cached: Cached,
    pub done: bool,
    pub valid: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum PhaseState {
    Enumerate {
        pending_dirs: Vec<String>,
        files: Vec<SavedFile>,
    },
    Size {
        files: Vec<SavedFile>,
    },
    Partial {
        jobs: Vec<SavedJob>,
    },
    Full {
        jobs: Vec<SavedJob>,
    },
    Fingerprint {
        jobs: Vec<SavedJob>,
    },
    Compare {
        entries: Vec<(SavedFile, Fingerprint)>,
        cursor: usize,
        groups: Vec<SavedGroup>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultArchive {
    pub magic: String,
    pub version: u32,
    pub saved_at: u64,
    pub options: Options,
    pub(crate) report: SavedReport,
}
impl ResultArchive {
    pub fn into_parts(self) -> (Options, Report) {
        (self.options, self.report.into())
    }
    pub fn referenced_paths(&self) -> impl Iterator<Item = &str> {
        self.options.roots.iter().filter_map(|p| p.to_str()).chain(
            self.report
                .groups
                .iter()
                .flat_map(|g| g.files.iter().map(|f| f.path.as_str())),
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressArchive {
    pub magic: String,
    pub version: u32,
    pub saved_at: u64,
    pub options: Options,
    pub disk: Disk,
    pub workers: usize,
    pub progress: Progress,
    pub stages: Vec<StageStats>,
    pub stage_elapsed_ms: u64,
    pub stage_start_hits: u64,
    pub stage_start_read_bytes: u64,
    pub warnings: Vec<String>,
    pub issues: Vec<String>,
    pub(crate) phase: PhaseState,
}
impl ProgressArchive {
    pub fn referenced_paths(&self) -> Vec<&str> {
        let mut paths = Vec::new();
        for root in &self.options.roots {
            if let Some(s) = root.to_str() {
                paths.push(s);
            }
        }
        match &self.phase {
            PhaseState::Enumerate {
                pending_dirs,
                files,
            } => {
                paths.extend(pending_dirs.iter().map(String::as_str));
                paths.extend(files.iter().map(|f| f.path.as_str()));
            }
            PhaseState::Size { files } => paths.extend(files.iter().map(|f| f.path.as_str())),
            PhaseState::Partial { jobs }
            | PhaseState::Full { jobs }
            | PhaseState::Fingerprint { jobs } => {
                paths.extend(jobs.iter().map(|j| j.file.path.as_str()));
            }
            PhaseState::Compare {
                entries, groups, ..
            } => {
                paths.extend(entries.iter().map(|(f, _)| f.path.as_str()));
                paths.extend(
                    groups
                        .iter()
                        .flat_map(|g| g.files.iter().map(|f| f.path.as_str())),
                );
            }
        }
        paths
    }
}

#[derive(Debug)]
pub enum LoadedFile {
    Result(ResultArchive),
    Progress(ProgressArchive),
}

#[derive(Deserialize)]
struct Header {
    magic: String,
    version: u32,
}

pub(crate) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn write_json(path: &Path, data: &impl Serialize) -> Result<(), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("无法创建目标目录 · {e}"))?;
    // Same-volume replacement. Only a successful exclusive create gives us
    // ownership of a temporary path, including in concurrent save requests.
    let (tmp, file) = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(
            ".dupscan-{}-{}-{id}.tmp",
            std::process::id(),
            now_millis()
        ));
        match fs::File::create_new(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("无法创建存档临时文件 · {e}")),
        }
    };
    let result = (|| -> io::Result<()> {
        let mut out = BufWriter::with_capacity(128 * 1024, file);
        serde_json::to_writer(&mut out, data)?;
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存存档失败 · {e}"));
    }
    Ok(())
}

pub fn save_result_file(path: &Path, options: &Options, report: &Report) -> Result<(), String> {
    let archive = ResultArchive {
        magic: RESULT_MAGIC.into(),
        version: RESULT_VERSION,
        saved_at: now_millis(),
        options: options.clone(),
        report: SavedReport::from(report),
    };
    validate_result(&archive)?;
    write_json(path, &archive)
}

pub fn save_progress_file(path: &Path, archive: &ProgressArchive) -> Result<(), String> {
    validate_progress(archive)?;
    write_json(path, archive)
}

// Compare path components rather than string prefixes ("docs" vs "docs-old").
// Structural validation must work without opening historical result files.
fn path_key(raw: &str) -> Result<PathBuf, String> {
    let path = platform::archive_path(raw)?;
    #[cfg(windows)]
    let path = PathBuf::from(path.to_string_lossy().to_lowercase());
    Ok(path)
}

fn roots(options: &Options) -> Result<Vec<PathBuf>, String> {
    options
        .validate()
        .map_err(|e| format!("存档配置无效 · {e}"))?;
    options
        .roots
        .iter()
        .map(|p| path_key(p.to_str().ok_or("存档根目录无效")?))
        .collect()
}

#[derive(Default)]
pub(crate) struct Members<'a> {
    ids: HashSet<u32>,
    paths: HashSet<PathBuf>,
    identities: HashSet<&'a str>,
}

impl<'a> Members<'a> {
    fn add(&mut self, f: &'a SavedFile, roots: &[PathBuf], numbered: bool) -> Result<(), String> {
        let path = path_key(&f.path)?;
        if !roots
            .iter()
            .any(|root| path != *root && path.starts_with(root))
        {
            return Err("存档中存在扫描目录之外的文件".into());
        }
        if f.size == 0 || !(0.0..=100.0).contains(&f.similarity) {
            return Err("存档已损坏：文件大小或相似度无效".into());
        }
        self.register(numbered.then_some(f.id), path, &f.stamp.identity)
    }

    pub(crate) fn check_cleanup_member(&mut self, f: &'a FileItem) -> Result<(), String> {
        if f.stamp.identity.is_empty() {
            return Err("清理结果缺少文件身份校验信息".into());
        }
        self.register(Some(f.id), path_key(&f.path)?, &f.stamp.identity)
    }

    fn register(
        &mut self,
        id: Option<u32>,
        path: PathBuf,
        identity: &'a str,
    ) -> Result<(), String> {
        if id.is_some_and(|id| !self.ids.insert(id))
            || !self.paths.insert(path)
            || (!identity.is_empty() && !self.identities.insert(identity))
        {
            return Err("文件编号、路径或身份重复".into());
        }
        Ok(())
    }
}

fn validate_groups(groups: &[SavedGroup], mode: Mode, roots: &[PathBuf]) -> Result<u64, String> {
    let mut group_ids = HashSet::new();
    let mut seen = Members::default();
    let mut total = 0u64;
    for g in groups {
        if g.files.len() < 2 || !group_ids.insert(g.id) {
            return Err("存档已损坏：组号重复或组成员不足".into());
        }
        let first = &g.files[0];
        let mut largest = 0u64;
        let mut size = 0u64;
        let mut score = 100.0f64;
        for f in &g.files {
            seen.add(f, roots, true)?;
            if f.stamp.identity.is_empty() {
                return Err("存档缺少文件身份校验信息".into());
            }
            if mode == Mode::Exact
                && (f.full.is_none()
                    || f.full != first.full
                    || f.size != first.size
                    || f.similarity != 100.)
            {
                return Err("精确重复组的文件大小或完整哈希不一致".into());
            }
            if mode == Mode::Similar && (f.kind != g.kind || f.kind == Kind::Other) {
                return Err("相似组内的文件类型不一致".into());
            }
            size = size.checked_add(f.size).ok_or("存档组大小溢出")?;
            largest = largest.max(f.size);
            score = score.min(f.similarity);
        }
        if g.savings != size - largest || (g.score - score).abs() > 1e-8 {
            return Err("存档组的节省空间或相似度统计不一致".into());
        }
        total = total.checked_add(g.savings).ok_or("存档总大小溢出")?;
    }
    Ok(total)
}

fn validate_result(archive: &ResultArchive) -> Result<(), String> {
    let r = &archive.report;
    if archive.magic != RESULT_MAGIC
        || archive.version != RESULT_VERSION
        || r.mode != archive.options.mode
        || !(1..=32).contains(&r.workers)
    {
        return Err("结果存档版本、扫描模式或并发数无效".into());
    }
    // A post-cleanup result can have fewer groups than its original report.
    let savings = validate_groups(&r.groups, r.mode, &roots(&archive.options)?)?;
    if r.groups.len() as u64 > r.progress.groups || savings > r.progress.savings {
        return Err("存档组数或节省空间超过扫描报告中的原始统计".into());
    }
    Ok(())
}

fn validate_jobs(jobs: &[SavedJob], roots: &[PathBuf], p: &Progress) -> Result<(), String> {
    let mut seen = Members::default();
    let mut done = 0;
    let mut hashes = HashMap::new();
    let (mut groups, mut savings) = (0, 0u64);
    for job in jobs {
        let f = &job.file;
        seen.add(f, roots, true)?;
        let cached = &job.cached;
        if cached.media.as_ref().is_some_and(|fp| !fp.matches(f.kind)) {
            return Err("进度存档中的内容指纹类型错误".into());
        }
        if !job.done && !job.valid {
            return Err("进度存档的待处理任务状态无效".into());
        }
        done += u64::from(job.done);
        if !job.valid || (!job.done && p.stage != Stage::Full) {
            continue;
        }
        if f.stamp.identity.is_empty() || f.stamp.identity != cached.identity {
            return Err("进度存档缺少已验证的文件身份".into());
        }
        if p.stage == Stage::Fingerprint {
            if cached.media.is_none() {
                return Err("已完成的任务缺少内容指纹".into());
            }
        } else if cached.partial.is_none() {
            return Err("已完成的任务缺少局部指纹".into());
        } else if f.size <= crate::hash::SAMPLE as u64
            && cached.full.is_some()
            && cached.full != cached.partial
        {
            return Err("小文件的完整哈希与全文件采样结果不一致".into());
        }
        if p.stage == Stage::Full && job.done {
            let digest = f.full.ok_or("已完成的任务缺少完整哈希")?;
            if cached.full != f.full {
                return Err("任务与缓存中的完整哈希不一致".into());
            }
            let count = hashes.entry((f.size, digest)).or_insert(0u64);
            *count += 1;
            if *count > 1 {
                groups += u64::from(*count == 2);
                savings = savings.checked_add(f.size).ok_or("存档总大小溢出")?;
            }
        }
    }
    if (p.done, p.groups, p.savings) != (done, groups, savings) {
        return Err("进度存档的完成数量或匹配统计不一致".into());
    }
    Ok(())
}

fn validate_comparison(
    entries: &[(SavedFile, Fingerprint)],
    cursor: usize,
    groups: &[SavedGroup],
    roots: &[PathBuf],
    p: &Progress,
) -> Result<(), String> {
    if cursor > entries.len()
        || cursor as u64 != p.done
        || groups.len() as u64 != p.groups
        || validate_groups(groups, Mode::Similar, roots)? != p.savings
    {
        return Err("进度存档的比对游标或相似组统计不一致".into());
    }
    let mut seen = Members::default();
    let mut compared = HashMap::new();
    for (i, (f, fp)) in entries.iter().enumerate() {
        seen.add(f, roots, true)?;
        if !fp.matches(f.kind) || f.stamp.identity.is_empty() {
            return Err("比对任务缺少文件身份或内容指纹类型错误".into());
        }
        if i < cursor {
            compared.insert(f.id, f);
        }
    }
    for f in groups.iter().flat_map(|g| &g.files) {
        let entry = compared.get(&f.id).ok_or("组成员不属于已完成的比对任务")?;
        if f.path != entry.path
            || f.stamp != entry.stamp
            || f.size != entry.size
            || f.kind != entry.kind
            || f.full != entry.full
            || f.modified != entry.modified
        {
            return Err("组成员与比对任务中的文件信息不一致".into());
        }
    }
    Ok(())
}

pub(crate) fn validate_progress(archive: &ProgressArchive) -> Result<(), String> {
    let p = &archive.progress;
    let roots = roots(&archive.options)?;
    let stages: &[Stage] = match archive.options.mode {
        Mode::Exact => &[Stage::Enumerate, Stage::Size, Stage::Partial, Stage::Full],
        Mode::Similar => &[Stage::Enumerate, Stage::Fingerprint, Stage::Compare],
    };
    let completed = archive.stages.len();
    let mut input = p.scanned;
    for (i, stage) in archive.stages.iter().enumerate() {
        if stages.get(i) != Some(&stage.stage)
            || stage.input != input
            || stage.output > input
            || (i == 0 && stage.output != p.eligible)
        {
            return Err("进度存档的历史阶段或候选文件数量不一致".into());
        }
        input = stage.output;
    }
    if archive.magic != PROGRESS_MAGIC
        || archive.version != PROGRESS_VERSION
        || !(1..=32).contains(&archive.workers)
        || !p.paused
        || p.done > p.total
        || p.eligible > p.scanned
        || archive.stage_start_hits > p.cache_hits
        || archive.stage_start_read_bytes > p.read_bytes
        || stages.get(completed) != Some(&p.stage)
        || (completed > 0 && input != p.total)
    {
        return Err("进度存档版本、阶段或计数无效，请重新扫描".into());
    }
    let (expected, total) = match &archive.phase {
        PhaseState::Enumerate { .. } => (Stage::Enumerate, 0),
        PhaseState::Size { files } => (Stage::Size, files.len()),
        PhaseState::Partial { jobs } => (Stage::Partial, jobs.len()),
        PhaseState::Full { jobs } => (Stage::Full, jobs.len()),
        PhaseState::Fingerprint { jobs } => (Stage::Fingerprint, jobs.len()),
        PhaseState::Compare { entries, .. } => (Stage::Compare, entries.len()),
    };
    if p.stage != expected
        || p.total != total as u64
        || (!matches!(p.stage, Stage::Full | Stage::Compare) && (p.groups != 0 || p.savings != 0))
    {
        return Err("进度存档的扫描阶段与候选文件不一致，请重新扫描".into());
    }
    match &archive.phase {
        PhaseState::Enumerate {
            pending_dirs,
            files,
        } => {
            let mut dirs = HashSet::new();
            for raw in pending_dirs {
                let dir = path_key(raw)?;
                if !roots.iter().any(|root| dir.starts_with(root)) || !dirs.insert(dir) {
                    return Err("进度存档含重复目录或超出扫描范围的目录".into());
                }
            }
            if files.len() as u64 != p.eligible {
                return Err("枚举进度与已保存的文件数不一致".into());
            }
            // Enumeration assigns final file IDs only after all folders finish.
            let mut seen = Members::default();
            for f in files {
                seen.add(f, &roots, false)?;
            }
            // A directory is committed atomically together with its discovered
            // children and files. A queued ancestor would scan those twice.
            if !dirs.is_disjoint(&seen.paths)
                || (!dirs.is_empty()
                    && dirs
                        .iter()
                        .chain(&seen.paths)
                        .any(|path| path.ancestors().skip(1).any(|p| dirs.contains(p))))
            {
                return Err("待扫描目录与已枚举的目录或文件重叠".into());
            }
        }
        PhaseState::Size { files } => {
            let mut seen = Members::default();
            for f in files {
                seen.add(f, &roots, true)?;
            }
        }
        PhaseState::Partial { jobs }
        | PhaseState::Full { jobs }
        | PhaseState::Fingerprint { jobs } => {
            validate_jobs(jobs, &roots, p)?;
        }
        PhaseState::Compare {
            entries,
            cursor,
            groups,
        } => {
            validate_comparison(entries, *cursor, groups, &roots, p)?;
        }
    }
    Ok(())
}

pub fn load_archive_file(path: &Path) -> Result<LoadedFile, String> {
    let bytes = fs::read(path).map_err(|e| format!("无法读取存档文件 · {e}"))?;
    let header: Header =
        serde_json::from_slice(&bytes).map_err(|_| "文件不是有效的 DupScan 存档或已损坏")?;
    let legacy_progress = header.magic == PROGRESS_MAGIC && header.version == 1;
    let expected = if header.magic == PROGRESS_MAGIC {
        PROGRESS_VERSION
    } else {
        RESULT_VERSION
    };
    if header.version != expected && !legacy_progress {
        return Err(format!(
            "不支持的存档版本（{}），请使用匹配的 DupScan 版本打开",
            header.version
        ));
    }
    match header.magic.as_str() {
        RESULT_MAGIC => {
            let archive: ResultArchive =
                serde_json::from_slice(&bytes).map_err(|e| format!("结果存档格式无效 · {e}"))?;
            validate_result(&archive)?;
            Ok(LoadedFile::Result(archive))
        }
        PROGRESS_MAGIC => {
            // Version 1 tasks without the retired 32-bin text fingerprint
            // (e.g. enumeration and exact scans) can still be resumed.
            let mut archive: ProgressArchive = serde_json::from_slice(&bytes).map_err(|e| {
                if legacy_progress {
                    "旧版进度存档无法读取。含旧文本指纹的进度请用 DupScan v1.0.0 继续，或重新扫描。"
                        .to_string()
                } else {
                    format!("进度存档格式无效 · {e}")
                }
            })?;
            if legacy_progress {
                archive.version = PROGRESS_VERSION;
            }
            validate_progress(&archive)?;
            Ok(LoadedFile::Progress(archive))
        }
        _ => Err("无法识别的存档类型，请选择 .dsres 或 .dsprog 文件".into()),
    }
}

#[cfg(feature = "desktop")]
pub(crate) fn validate_sandbox_paths<'a>(
    sandbox: &Path,
    paths: impl Iterator<Item = &'a str>,
) -> Result<(), String> {
    let root = PathBuf::from(platform::display_path(sandbox));
    let mut checked = HashSet::new();
    for raw in paths {
        let path = platform::archive_path(raw)?;
        let relative = path
            .strip_prefix(&root)
            .map_err(|_| "沙盒模式仅能读写沙盒目录内的文件")?;
        let mut dir = root.clone();
        for part in relative {
            dir.push(part);
            if checked.contains(&dir) {
                continue;
            }
            match fs::symlink_metadata(&dir) {
                Ok(meta) if platform::special(&meta) => {
                    return Err("沙盒模式不能通过联接或链接读写存档".into())
                }
                Ok(_) => {
                    checked.insert(dir.clone());
                }
                // Save dialogs may select a new path, and results may refer
                // to a missing file. Existing ancestors must still be safe.
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(format!("无法检查沙盒路径 · {e}")),
            }
        }
    }
    Ok(())
}

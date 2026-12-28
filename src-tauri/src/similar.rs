use crate::{
    edit::{self, PreparedText},
    media::{self, Fingerprint, TextPool, MINHASH_LEN, SHORT_TEXT_MAX_CHARS},
    model::*,
};
use rayon::{prelude::*, ThreadPool};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

const PARALLEL_BATCH_SIZE: usize = 128;
const PARALLEL_MIN_REMAINING: usize = 32;

/// A BK-tree indexes only Image and Video group representatives. Every accepted
/// file has to match the representative itself, so a chain cannot bridge groups.
struct Branch {
    anchors: Vec<usize>,
    edges: Vec<(u32, usize)>,
}
#[derive(Default)]
struct BkIndex {
    roots: HashMap<Kind, usize>,
    branches: Vec<Branch>,
}
pub(crate) type Entry = (FileItem, Fingerprint);

#[derive(Default)]
pub(crate) struct CompareLive {
    pub cursor: usize,
    pub groups: Vec<Group>,
}

impl BkIndex {
    fn insert(&mut self, id: usize, entries: &[Entry]) {
        let (item, fp) = &entries[id];
        let next = self.branches.len();
        let mut cursor = self.roots.get(&item.kind).copied();
        while let Some(i) = cursor {
            let branch = &mut self.branches[i];
            let distance = fp.distance(&entries[branch.anchors[0]].1);
            if distance == 0 {
                branch.anchors.push(id);
                return;
            }
            if let Some((_, child)) = branch.edges.iter().find(|(d, _)| *d == distance) {
                cursor = Some(*child)
            } else {
                branch.edges.push((distance, next));
                break;
            }
        }
        self.roots.entry(item.kind).or_insert(next);
        self.branches.push(Branch {
            anchors: vec![id],
            edges: vec![],
        });
    }
    fn candidates(
        &self,
        id: usize,
        entries: &[Entry],
        threshold: u8,
        control: &Control,
    ) -> Result<Vec<usize>, String> {
        let (item, fp) = &entries[id];
        let mut stack: Vec<_> = self.roots.get(&item.kind).copied().into_iter().collect();
        let mut result = vec![];
        let radius = fp.radius(threshold);
        while let Some(i) = stack.pop() {
            control.check()?;
            let branch = &self.branches[i];
            let d = fp.distance(&entries[branch.anchors[0]].1);
            if d <= radius {
                result.extend_from_slice(&branch.anchors);
            }
            stack.extend(
                branch
                    .edges
                    .iter()
                    .filter(|(dist, _)| dist.abs_diff(d) <= radius)
                    .map(|(_, next)| *next),
            );
        }
        Ok(result)
    }
}

#[inline]
fn band_params(threshold: u8) -> (usize, usize) {
    // A single substitution can change four shingles. With dispersed edits at
    // 85%, Jaccard can be as low as ~0.25, so use pairs of lanes for recall.
    if threshold >= 95 {
        (4, 32)
    } else if threshold >= 90 {
        (3, 42)
    } else {
        (2, 64)
    }
}

#[inline]
fn band_bucket(sig: &[u32; MINHASH_LEN], band: usize, rows: usize, mask: usize) -> usize {
    let start = band * rows;
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &v in &sig[start..start + rows] {
        h ^= u64::from(v);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    (h as usize) & mask
}

/// Flat chained hash tables (no key storage, zero per-bucket Vec allocations)
/// for 128-lane MinHash LSH banding.
struct LshIndex {
    rows: usize,
    bands: usize,
    mask: usize,
    anchors: Vec<usize>,
    heads: Vec<Vec<u32>>,
    next: Vec<Vec<u32>>,
}
impl LshIndex {
    fn new(threshold: u8, expected_texts: usize) -> Self {
        let (rows, bands) = if threshold == 100 {
            (4, 0)
        } else {
            band_params(threshold)
        };
        let buckets = (expected_texts.max(16).saturating_mul(2))
            .next_power_of_two()
            .min(262_144);
        Self {
            rows,
            bands,
            mask: buckets - 1,
            anchors: Vec::new(),
            heads: (0..bands).map(|_| vec![u32::MAX; buckets]).collect(),
            next: (0..bands).map(|_| Vec::new()).collect(),
        }
    }
    fn insert(&mut self, entry_id: usize, sig: &[u32; MINHASH_LEN]) {
        if self.bands == 0 {
            return;
        }
        let slot = self.anchors.len() as u32;
        self.anchors.push(entry_id);
        for b in 0..self.bands {
            let bucket = band_bucket(sig, b, self.rows, self.mask);
            let prev = self.heads[b][bucket];
            self.next[b].push(prev);
            self.heads[b][bucket] = slot;
        }
    }
    fn query(
        &self,
        sig: &[u32; MINHASH_LEN],
        lengths: std::ops::RangeInclusive<u32>,
        entries: &[Entry],
        buf: &mut Candidates,
    ) {
        if self.anchors.is_empty() {
            return;
        }
        // Only track actual matches, rather than zeroing an array the size of
        // the entire index for every Rayon job.
        buf.seen.clear();
        for b in 0..self.bands {
            let bucket = band_bucket(sig, b, self.rows, self.mask);
            let start = b * self.rows;
            let band = start..start + self.rows;
            let mut cur = self.heads[b][bucket];
            while cur != u32::MAX {
                let idx = cur as usize;
                let id = self.anchors[idx];
                if let Fingerprint::Text {
                    chars,
                    minhash: Some(other),
                    ..
                } = &entries[id].1
                {
                    // Bucket collisions depend on table capacity. Only accept a
                    // real band match, including in the smaller batch index.
                    if lengths.contains(chars)
                        && sig[band.clone()] == other[band.clone()]
                        && buf.seen.insert(id)
                    {
                        buf.ids.push(id);
                    }
                }
                cur = self.next[b][idx];
            }
        }
    }
}

#[derive(Default)]
struct Candidates {
    ids: Vec<usize>,
    seen: HashSet<usize>,
}

// At the lowest allowed threshold (50%), a 128-char query can still
// match a 256-char anchor. Store both sides of that boundary by length.
const LENGTH_INDEX_MAX: u32 = 2 * SHORT_TEXT_MAX_CHARS;

struct TextIndex {
    exact: HashMap<[u8; 32], usize>,
    short_by_len: Vec<Vec<usize>>,
    lsh: LshIndex,
}
impl TextIndex {
    fn new(threshold: u8, expected_texts: usize) -> Self {
        Self {
            exact: HashMap::new(),
            short_by_len: vec![Vec::new(); LENGTH_INDEX_MAX as usize + 1],
            lsh: LshIndex::new(threshold, expected_texts),
        }
    }
    fn insert(&mut self, entry_id: usize, fp: &Fingerprint) {
        if let Fingerprint::Text {
            chars,
            normalized,
            minhash,
            ..
        } = fp
        {
            self.exact.entry(*normalized).or_insert(entry_id);
            if *chars <= LENGTH_INDEX_MAX {
                self.short_by_len[*chars as usize].push(entry_id);
            }
            if let Some(sig) = minhash {
                self.lsh.insert(entry_id, sig);
            }
        }
    }
    fn exact_match(&self, fp: &Fingerprint) -> Option<usize> {
        if let Fingerprint::Text { normalized, .. } = fp {
            self.exact.get(normalized).copied()
        } else {
            None
        }
    }
    fn candidates(&self, fp: &Fingerprint, threshold: u8, entries: &[Entry], buf: &mut Candidates) {
        buf.ids.clear();
        if threshold == 100 {
            return;
        }
        let Fingerprint::Text { chars, minhash, .. } = fp else {
            return;
        };
        let c = u64::from(*chars);
        let min_len = (c * u64::from(threshold)).div_ceil(100) as u32;
        let max_len = (c * 100 / u64::from(threshold)).min(u64::from(u32::MAX)) as u32;
        let limit = if *chars <= SHORT_TEXT_MAX_CHARS {
            LENGTH_INDEX_MAX
        } else {
            SHORT_TEXT_MAX_CHARS
        };
        if min_len <= limit {
            for ids in &self.short_by_len[min_len as usize..=max_len.min(limit) as usize] {
                buf.ids.extend_from_slice(ids);
            }
        }
        if let Some(sig) = minhash {
            self.lsh.query(sig, min_len..=max_len, entries, buf);
        }
    }
}

struct Index {
    bk: BkIndex,
    text: TextIndex,
}
impl Index {
    fn new(threshold: u8, expected_texts: usize) -> Self {
        Self {
            bk: BkIndex::default(),
            text: TextIndex::new(threshold, expected_texts),
        }
    }
    fn insert(&mut self, id: usize, entries: &[Entry]) {
        let (item, fp) = &entries[id];
        if item.kind == Kind::Text {
            self.text.insert(id, fp);
        } else {
            self.bk.insert(id, entries);
        }
    }
}

#[derive(Default)]
struct MatchOutcome {
    best: Option<usize>,
    best_score: f64,
    issues: Vec<String>,
}

struct Scorer<'a> {
    entries: &'a [Entry],
    threshold: u8,
    control: &'a Control,
    texts: Mutex<TextPool>,
    // HDD scans can score in parallel but must serialize cache misses.
    io_gate: Option<Mutex<()>>,
}
impl Scorer<'_> {
    fn load(&self, item: &FileItem) -> Result<Arc<PreparedText>, String> {
        if let Some(hit) = self.texts.lock().unwrap().get_cached(item.id) {
            return Ok(hit);
        }
        let _guard = self.io_gate.as_ref().map(|gate| gate.lock().unwrap());
        if _guard.is_some() {
            if let Some(hit) = self.texts.lock().unwrap().get_cached(item.id) {
                return Ok(hit);
            }
        }
        let loaded = media::load_prepared_from_disk(item, self.control)?;
        self.texts.lock().unwrap().insert(item.id, loaded.clone());
        Ok(loaded)
    }

    fn consider(
        &self,
        anchor: usize,
        id: usize,
        query_prepared: &mut Option<Arc<PreparedText>>,
        outcome: &mut MatchOutcome,
    ) -> Result<bool, String> {
        let (item, fp) = &self.entries[id];
        let (base, other) = &self.entries[anchor];
        let threshold = self.threshold;
        let control = self.control;
        let MatchOutcome {
            best,
            best_score,
            issues,
        } = outcome;
        let min_score = (*best_score).max(f64::from(threshold));
        let score = match media::quick_score(other, fp, threshold, min_score) {
            Some(s) => s,
            None => {
                let right = match query_prepared {
                    Some(p) => p.clone(),
                    None => match self.load(item) {
                        Ok(p) => {
                            *query_prepared = Some(p.clone());
                            p
                        }
                        Err(e) => {
                            control.check()?;
                            issues.push(e);
                            return Ok(false);
                        }
                    },
                };
                let left = match self.load(base) {
                    Ok(p) => p,
                    Err(e) => {
                        control.check()?;
                        issues.push(e);
                        return Ok(false);
                    }
                };
                let (Fingerprint::Text { chars: x, .. }, Fingerprint::Text { chars: y, .. }) =
                    (other, fp)
                else {
                    unreachable!("quick_score returns None only for text pairs");
                };
                let longer = (*x).max(*y);
                let max_dist = media::max_allowed_dist(longer, threshold, min_score);
                match edit::score_prepared(&left, &right, longer, max_dist, control) {
                    Ok(Some(s)) => s,
                    Ok(None) => 0.,
                    Err(e) => {
                        control.check()?;
                        issues.push(e);
                        return Ok(false);
                    }
                }
            }
        };
        if score + 1e-8 >= f64::from(threshold)
            && (score > *best_score
                || ((score - *best_score).abs() <= 1e-12 && best.is_some_and(|b| anchor < b)))
        {
            *best = Some(anchor);
            *best_score = score;
            return Ok(score >= 100.);
        }
        Ok(false)
    }

    fn score(
        &self,
        id: usize,
        index: &Index,
        buf: &mut Candidates,
        mut outcome: MatchOutcome,
    ) -> Result<MatchOutcome, String> {
        self.control.check()?;
        let (item, fp) = &self.entries[id];
        if item.kind == Kind::Text {
            if let Some(anchor) = index.text.exact_match(fp) {
                outcome.best = Some(anchor);
                outcome.best_score = 100.;
                return Ok(outcome);
            }
            index.text.candidates(fp, self.threshold, self.entries, buf);
            if let Fingerprint::Text {
                minhash: Some(query),
                ..
            } = fp
            {
                if buf.ids.len() > 2 {
                    buf.ids.sort_by_cached_key(|&id| {
                        let matches = match &self.entries[id].1 {
                            Fingerprint::Text {
                                minhash: Some(sig), ..
                            } => media::minhash_matches(sig, query),
                            _ => 0,
                        };
                        (std::cmp::Reverse(matches), id)
                    });
                }
            }
        } else {
            buf.ids = index
                .bk
                .candidates(id, self.entries, self.threshold, self.control)?;
            // At score 100, stop at the earliest representative regardless of BK-tree shape.
            buf.ids.sort_unstable();
        }
        let mut prepared = None;
        for &anchor in &buf.ids {
            self.control.check()?;
            if self.consider(anchor, id, &mut prepared, &mut outcome)? {
                break;
            }
        }
        Ok(outcome)
    }
}

pub(crate) fn compare_from(
    entries: &[Entry],
    threshold: u8,
    control: &Control,
    live: &Mutex<CompareLive>,
    pool: Option<&ThreadPool>,
    disk: Disk,
) -> Result<(), String> {
    let expected_texts = entries.iter().filter(|(f, _)| f.kind == Kind::Text).count();
    let mut index = Index::new(threshold, expected_texts);
    let scorer = Scorer {
        entries,
        threshold,
        control,
        texts: Mutex::new(TextPool::default()),
        io_gate: (disk == Disk::Hdd).then(Mutex::default),
    };
    let mut grouped = HashMap::<usize, (usize, u64)>::new();
    // Rebuild indices and representative map deterministically when resuming.
    let mut matched_ids = HashSet::new();
    let mut anchor_to_group = HashMap::new();
    let start_cursor = {
        let completed = live.lock().unwrap();
        for (idx, g) in completed.groups.iter().enumerate() {
            if let Some(first) = g.files.first() {
                let max_size = g.files.iter().map(|f| f.size).max().unwrap_or(0);
                anchor_to_group.insert(first.id, (idx, max_size));
            }
            for f in g.files.iter().skip(1) {
                matched_ids.insert(f.id);
            }
        }
        completed.cursor
    };
    if start_cursor > 0 {
        for id in 0..start_cursor.min(entries.len()) {
            control.check()?;
            let item = &entries[id].0;
            if !matched_ids.contains(&item.id) {
                index.insert(id, entries);
                if let Some(&info) = anchor_to_group.get(&item.id) {
                    grouped.insert(id, info);
                }
            }
        }
    }

    let mut commit_entry =
        |id: usize, outcome: MatchOutcome, index: &mut Index| -> Result<bool, String> {
            let item = &entries[id].0;
            for err in outcome.issues {
                control.issue(&item.path, err);
            }
            let mut became_anchor = false;
            // Commit an entire match at once, never an anchor without its second file.
            control.commit(|p| {
                let mut state = live.lock().unwrap();
                if let Some(anchor) = outcome.best {
                    let groups = &mut state.groups;
                    let (i, max_size) = grouped.entry(anchor).or_insert_with(|| {
                        let a = entries[anchor].0.clone();
                        let size = a.size;
                        let idx = groups.len();
                        groups.push(Group::new(idx as u32, vec![a], 100.));
                        p.groups += 1;
                        (idx, size)
                    });
                    let g = &mut groups[*i];
                    g.score = g.score.min(outcome.best_score);
                    let extra = item.size.min(*max_size);
                    *max_size = (*max_size).max(item.size);
                    g.savings += extra;
                    let mut matched = item.clone();
                    matched.similarity = outcome.best_score;
                    g.files.push(matched);
                    p.savings += extra;
                } else {
                    index.insert(id, entries);
                    became_anchor = true;
                }
                state.cursor = id + 1;
                p.done += 1;
            })?;
            Ok(became_anchor)
        };

    let mut cursor = start_cursor;
    let use_parallel = pool.is_some_and(|p| p.current_num_threads() > 1);
    let mut buf = Candidates::default();

    while cursor < entries.len() {
        control.check()?;
        if let Some(pool) =
            pool.filter(|_| use_parallel && entries.len() - cursor >= PARALLEL_MIN_REMAINING)
        {
            let end = (cursor + PARALLEL_BATCH_SIZE).min(entries.len());
            let results: Vec<_> = pool.install(|| {
                (cursor..end)
                    .into_par_iter()
                    .map_init(Candidates::default, |buf, id| {
                        scorer.score(id, &index, buf, MatchOutcome::default())
                    })
                    .collect()
            });
            // The same candidate rule must apply within and across batches.
            // No decision depends on the cursor where a checkpoint was taken.
            let mut additions = Index::new(threshold, (end - cursor).min(expected_texts));
            for (id, result) in (cursor..end).zip(results) {
                let mut outcome = result?;
                if outcome.best_score < 100. {
                    outcome = scorer.score(id, &additions, &mut buf, outcome)?;
                }
                if commit_entry(id, outcome, &mut index)? {
                    additions.insert(id, entries);
                }
            }
            cursor = end;
        } else {
            let outcome = scorer.score(cursor, &index, &mut buf, MatchOutcome::default())?;
            commit_entry(cursor, outcome, &mut index)?;
            cursor += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::ThreadPoolBuilder;

    fn text_entry(id: u32, content: &str) -> Entry {
        let fp = media::fingerprint_text_bytes(content.as_bytes()).unwrap();
        (
            FileItem {
                id,
                path: format!("novel-{id:04}.txt"),
                size: content.len() as u64,
                modified: 0,
                kind: Kind::Text,
                width: 0,
                height: 0,
                similarity: 100.,
                stamp: Stamp::default(),
                full: None,
            },
            fp,
        )
    }

    #[test]
    fn appending_to_large_group_keeps_existing_members_in_place() {
        let entries: Vec<_> = (0..4096)
            .map(|id| {
                (
                    FileItem {
                        id,
                        path: format!("sample-{id}.png"),
                        size: 25,
                        modified: 0,
                        kind: Kind::Image,
                        width: 10,
                        height: 10,
                        similarity: 100.,
                        stamp: Stamp::default(),
                        full: None,
                    },
                    Fingerprint::Image {
                        hash: 42,
                        flat: None,
                        width: 10,
                        height: 10,
                    },
                )
            })
            .collect();
        let live = Mutex::new(CompareLive::default());
        let ctl = Control::default();
        compare_from(&entries[..2], 85, &ctl, &live, None, Disk::Ssd).unwrap();
        let first_path = live.lock().unwrap().groups[0].files[0].path.as_ptr();
        for end in [3, 4, 5, 511, 512, 2048, 4096] {
            compare_from(&entries[..end], 85, &ctl, &live, None, Disk::Ssd).unwrap();
            let state = live.lock().unwrap();
            assert_eq!(state.cursor, end);
            assert_eq!(state.groups.len(), 1);
            let files = &state.groups[0].files;
            assert_eq!(files.len(), end);
            assert_eq!(files[0].path.as_ptr(), first_path);
            assert_eq!(state.groups[0].savings, (end as u64 - 1) * 25);
        }
        let progress = ctl.snapshot();
        assert_eq!((progress.done, progress.groups), (4096, 1));
        assert_eq!(progress.savings, 4095 * 25);
    }

    #[test]
    fn short_exact_boundary_and_large_novel_matching() {
        // Long UTF-8 novel with header/footer edits.
        let mut chapters = String::new();
        for i in 0..4000 {
            chapters.push_str(&format!(
                "第{i}章 青云山夜色如墨，林中风声鹤唳，少年执剑静立于石阶之上，心念电转之间已然明悟了剑意真谛。"
            ));
        }
        let modified = format!("【某小说网首发广告】{}\n【求收藏求推荐】", chapters);
        let e1 = text_entry(0, &chapters);
        let e2 = text_entry(1, &modified);
        let e3 = text_entry(2, &chapters.replace("青云山", "落霞谷"));
        let unrelated_src: String = (0..4000)
            .map(|i| {
                format!(
                    "条目{i}: 量子计算与分布式存储系统在高并发数据库事务日志压缩中的工程实践分析。"
                )
            })
            .collect();
        let e4 = text_entry(3, &unrelated_src);
        let entries = vec![e1, e2, e3, e4];
        let live = Mutex::new(CompareLive::default());
        compare_from(&entries, 85, &Control::default(), &live, None, Disk::Ssd).unwrap();
        let groups = &live.lock().unwrap().groups;
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].files.len(), 3);
        assert!(groups[0].score >= 85.);

        // Crossing the edit-distance limit requires the shared MinHash index.
        let boundary = "甲乙丙丁戊己庚辛".repeat(4096); // 32768 chars
        let boundary_plus = format!("{boundary}尾"); // 32769 chars
        let b_entries = vec![text_entry(10, &boundary), text_entry(11, &boundary_plus)];
        let live_b = Mutex::new(CompareLive::default());
        compare_from(
            &b_entries,
            85,
            &Control::default(),
            &live_b,
            None,
            Disk::Ssd,
        )
        .unwrap();
        assert_eq!(live_b.lock().unwrap().groups.len(), 1);
        assert_eq!(live_b.lock().unwrap().groups[0].files.len(), 2);
    }

    #[test]
    fn parallel_batch_matches_single_threaded_deterministically() {
        let mut entries = Vec::new();
        for i in 0..200u32 {
            // Long inputs never need disk access to these synthetic paths.
            let base = char::from_u32(0x4e00 + i)
                .unwrap()
                .to_string()
                .repeat(33_000);
            entries.push(text_entry(i * 2, &base));
            if i % 3 == 0 {
                entries.push(text_entry(i * 2 + 1, &base[..base.len() - 3]));
            }
        }
        let seq_live = Mutex::new(CompareLive::default());
        compare_from(
            &entries,
            85,
            &Control::default(),
            &seq_live,
            None,
            Disk::Ssd,
        )
        .unwrap();
        let pool = ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        let par_live = Mutex::new(CompareLive::default());
        compare_from(
            &entries,
            85,
            &Control::default(),
            &par_live,
            Some(&pool),
            Disk::Ssd,
        )
        .unwrap();

        let resumed = Mutex::new(CompareLive::default());
        let ctl = Control::default();
        for end in [57, 136, entries.len()] {
            compare_from(&entries[..end], 85, &ctl, &resumed, Some(&pool), Disk::Hdd).unwrap();
        }
        assert_eq!(ctl.snapshot().errors, 0);
        let sg = seq_live.lock().unwrap().groups.clone();
        assert_eq!(sg.len(), 67);
        assert_eq!(
            serde_json::to_value(&sg).unwrap(),
            serde_json::to_value(&resumed.lock().unwrap().groups).unwrap()
        );
        let pg = par_live.lock().unwrap().groups.clone();
        assert_eq!(sg.len(), pg.len());
        for (a, b) in sg.iter().zip(pg.iter()) {
            assert_eq!(a.score, b.score);
            assert_eq!(a.savings, b.savings);
            let aids: Vec<_> = a.files.iter().map(|f| f.id).collect();
            let bids: Vec<_> = b.files.iter().map(|f| f.id).collect();
            assert_eq!(aids, bids);
        }
    }
}

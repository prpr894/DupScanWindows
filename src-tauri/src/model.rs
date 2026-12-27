use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        Condvar, Mutex,
    },
    time::{Duration, Instant},
};

pub const CANCELLED: &str = "扫描已取消";

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Exact,
    Similar,
}

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Disk {
    #[default]
    Auto,
    Ssd,
    Hdd,
}

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Image,
    Text,
    Video,
    #[default]
    Other,
}

impl Kind {
    pub fn classify(extension: &str) -> Self {
        match extension {
            "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif" => Self::Image,
            "txt" | "md" | "json" | "log" | "csv" | "xml" | "java" | "kt" | "py" | "rs"
            | "toml" | "ini" | "yaml" | "yml" | "ts" | "tsx" | "js" | "jsx" | "html" | "css"
            | "sql" | "c" | "cpp" | "h" | "go" | "srt" | "tsv" | "vue" | "jsonl" => Self::Text,
            "mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg"
            | "mts" | "m2ts" => Self::Video,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub roots: Vec<PathBuf>,
    pub mode: Mode,
    pub kinds: Vec<Kind>,
    pub threshold: u8,
    pub min_bytes: u64,
    pub max_bytes: u64,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
    pub excluded_dirs: Vec<String>,
    pub disk: Disk,
    pub workers: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            roots: vec![],
            mode: Mode::Exact,
            kinds: vec![Kind::Image, Kind::Text, Kind::Video],
            threshold: 85,
            min_bytes: 0,
            max_bytes: 0,
            includes: vec![],
            excludes: vec![],
            excluded_dirs: [
                "Windows",
                "System Volume Information",
                "$RECYCLE.BIN",
                "node_modules",
                ".git",
            ]
            .map(String::from)
            .into(),
            disk: Disk::Auto,
            workers: 0,
        }
    }
}
impl Options {
    pub fn validate(&self) -> Result<(), String> {
        if self.roots.is_empty() {
            return Err("请先添加一个文件夹".into());
        }
        if self.max_bytes != 0 && self.min_bytes > self.max_bytes {
            return Err("最小文件大小不能超过最大值".into());
        }
        if self.mode == Mode::Similar && !self.kinds.iter().any(|&k| k != Kind::Other) {
            return Err("请选择至少一种相似内容类型".into());
        }
        if !(50..=100).contains(&self.threshold) {
            return Err("相似度阈值应在 50% 至 100% 之间".into());
        }
        if self.workers > 32 {
            return Err("并发数最多为 32".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub mtime: u64,
    pub identity: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileItem {
    pub id: u32,
    pub path: String,
    pub size: u64,
    pub modified: i64,
    pub kind: Kind,
    pub width: u32,
    pub height: u32,
    pub similarity: f64,
    #[serde(skip)]
    pub(crate) stamp: Stamp,
    #[serde(skip)]
    pub(crate) full: Option<[u8; 32]>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: u32,
    pub kind: Kind,
    pub score: f64,
    pub savings: u64,
    pub files: Vec<FileItem>,
}
impl Group {
    pub(crate) fn new(id: u32, files: Vec<FileItem>, score: f64) -> Self {
        let savings = files.iter().map(|f| f.size).sum::<u64>()
            - files.iter().map(|f| f.size).max().unwrap_or(0);
        Self {
            id,
            kind: files[0].kind,
            score,
            savings,
            files,
        }
    }
}

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    #[default]
    Enumerate,
    Size,
    Partial,
    Full,
    Fingerprint,
    Compare,
    Done,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub stage: Stage,
    pub scanned: u64,
    pub eligible: u64,
    pub done: u64,
    pub total: u64,
    pub errors: u64,
    pub skipped: u64,
    pub groups: u64,
    pub savings: u64,
    pub read_bytes: u64,
    pub cache_hits: u64,
    pub elapsed_ms: u64,
    pub rate: u64,
    pub paused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageStats {
    pub stage: Stage,
    pub input: u64,
    pub output: u64,
    pub elapsed_ms: f64,
    pub hits: u64,
    pub read_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub mode: Mode,
    pub partial: bool,
    pub disk: Disk,
    pub workers: usize,
    pub progress: Progress,
    pub stages: Vec<StageStats>,
    pub warnings: Vec<String>,
    pub issues: Vec<String>,
    pub groups: Vec<Group>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelPrompt {
    pub groups: u64,
    pub savings: u64,
    pub was_paused: bool,
}

const RUNNING: u8 = 0;
const DISCARD: u8 = 1;
const KEEP: u8 = 2;

#[derive(Default)]
struct State {
    progress: Progress,
    paused_at: Option<Instant>,
    paused_time: std::time::Duration,
    issues: Vec<String>,
}

/// Cooperative gates are checked both at file boundaries and inside long reads.
pub struct Control {
    start: Instant,
    base_elapsed: std::time::Duration,
    state: Mutex<State>,
    changed: Condvar,
    stop: AtomicU8,
    paused: AtomicBool,
    scanned: AtomicU64,
    eligible: AtomicU64,
    skipped: AtomicU64,
    read_bytes: AtomicU64,
    cache_hits: AtomicU64,
}
impl Default for Control {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            base_elapsed: std::time::Duration::ZERO,
            state: Mutex::default(),
            changed: Condvar::new(),
            stop: AtomicU8::new(RUNNING),
            paused: AtomicBool::new(false),
            scanned: AtomicU64::new(0),
            eligible: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            read_bytes: AtomicU64::new(0),
            cache_hits: AtomicU64::new(0),
        }
    }
}
impl Control {
    /// Construct a control initialized in the paused state from a saved progress checkpoint.
    pub fn from_checkpoint(progress: &Progress, issues: &[String]) -> Self {
        let now = Instant::now();
        let mut initial = progress.clone();
        initial.paused = true;
        Self {
            start: now,
            base_elapsed: std::time::Duration::from_millis(progress.elapsed_ms),
            state: Mutex::new(State {
                progress: initial,
                paused_at: Some(now),
                paused_time: std::time::Duration::ZERO,
                issues: issues.to_vec(),
            }),
            changed: Condvar::new(),
            stop: AtomicU8::new(RUNNING),
            paused: AtomicBool::new(true),
            scanned: AtomicU64::new(progress.scanned),
            eligible: AtomicU64::new(progress.eligible),
            skipped: AtomicU64::new(progress.skipped),
            read_bytes: AtomicU64::new(progress.read_bytes),
            cache_hits: AtomicU64::new(progress.cache_hits),
        }
    }
    pub(crate) fn publish_checkpoint(&self, publish: impl FnOnce()) {
        let _state = self.state.lock().unwrap();
        publish();
        self.changed.notify_all();
    }
    /// A transition may have consumed its previous phase (e.g. enumeration)
    /// before publishing the new work list. Never save an intermediate state.
    /// Returning None from capture waits with the state mutex released.
    pub(crate) fn with_paused_state<R>(
        &self,
        mut capture: impl FnMut(&Progress, &[String], Duration) -> Result<Option<R>, String>,
    ) -> Result<R, String> {
        let mut s = self.state.lock().unwrap();
        loop {
            if self.cancelled() || s.progress.stage == Stage::Done {
                return Err("任务已结束，无法保存进度".into());
            }
            if s.paused_at.is_none() {
                return Err("请先暂停扫描后再保存进度".into());
            }
            if let Some(value) =
                capture(&self.snapshot_locked(&s), &s.issues, self.active_time(&s))?
            {
                return Ok(value);
            }
            let (state, status) = self
                .changed
                .wait_timeout(s, Duration::from_secs(5))
                .unwrap();
            if status.timed_out() {
                return Err("扫描阶段正在切换，暂时无法保存进度，请重试".into());
            }
            s = state;
        }
    }
    pub fn set_paused(&self, paused: bool) {
        let mut state = self.state.lock().unwrap();
        if !self.cancelled() && state.progress.stage != Stage::Done {
            self.pause_locked(&mut state, paused);
        }
    }
    fn pause_locked(&self, state: &mut State, paused: bool) {
        if paused {
            state.paused_at.get_or_insert_with(Instant::now);
        } else if let Some(t) = state.paused_at.take() {
            state.paused_time += t.elapsed();
        }
        self.paused.store(paused, Ordering::Release);
        self.changed.notify_all();
    }
    pub fn cancel(&self) {
        self.stop_locked(&mut self.state.lock().unwrap(), DISCARD);
    }
    fn stop_locked(&self, state: &mut State, choice: u8) {
        if !self.cancelled() && state.progress.stage != Stage::Done {
            self.stop.store(choice, Ordering::Release);
            self.pause_locked(state, false);
        }
    }
    /// Freeze the same set of matches the dialog will offer, independent of event latency.
    pub fn request_cancel(&self) -> Result<Option<CancelPrompt>, String> {
        let mut state = self.state.lock().unwrap();
        if self.cancelled() || state.progress.stage == Stage::Done {
            return Err("任务已结束".into());
        }
        if state.progress.groups == 0 {
            self.stop_locked(&mut state, DISCARD);
            return Ok(None);
        }
        let prompt = CancelPrompt {
            groups: state.progress.groups,
            savings: state.progress.savings,
            was_paused: state.paused_at.is_some(),
        };
        self.pause_locked(&mut state, true);
        Ok(Some(prompt))
    }
    pub fn cancel_and_keep(&self) {
        let mut state = self.state.lock().unwrap();
        let choice = if state.progress.groups > 0 {
            KEEP
        } else {
            DISCARD
        };
        self.stop_locked(&mut state, choice);
    }
    pub fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire) != RUNNING
    }
    pub(crate) fn keeping(&self) -> bool {
        self.stop.load(Ordering::Acquire) == KEEP
    }
    /// Only the matching stages may finalize a non-empty, explicitly retained result.
    pub(crate) fn allow_partial(&self, result: Result<(), String>) -> Result<(), String> {
        match result {
            Err(e) if e == CANCELLED && self.keeping() => Ok(()),
            other => other,
        }
    }
    /// Match publication and the decision to stop must be mutually exclusive.
    pub(crate) fn commit(&self, f: impl FnOnce(&mut Progress)) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        while s.paused_at.is_some() && !self.cancelled() {
            s = self.changed.wait(s).unwrap();
        }
        if self.cancelled() {
            return Err(CANCELLED.into());
        }
        f(&mut s.progress);
        Ok(())
    }
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.paused.load(Ordering::Acquire) {
            let mut s = self.state.lock().unwrap();
            while s.paused_at.is_some() && !self.cancelled() {
                s = self.changed.wait(s).unwrap();
            }
        }
        self.check_cancelled()
    }
    /// During initial root setup, finish building a saveable queue even if
    /// paused. Directory traversal itself still waits at the regular gate.
    pub(crate) fn check_cancelled(&self) -> Result<(), String> {
        if self.cancelled() {
            Err(CANCELLED.to_string())
        } else {
            Ok(())
        }
    }
    pub fn snapshot(&self) -> Progress {
        self.snapshot_locked(&self.state.lock().unwrap())
    }
    fn snapshot_locked(&self, s: &State) -> Progress {
        let mut p = s.progress.clone();
        p.scanned = self.scanned.load(Ordering::Relaxed);
        p.eligible = self.eligible.load(Ordering::Relaxed);
        p.skipped = self.skipped.load(Ordering::Relaxed);
        p.read_bytes = self.read_bytes.load(Ordering::Relaxed);
        p.cache_hits = self.cache_hits.load(Ordering::Relaxed);
        p.paused = s.paused_at.is_some();
        let elapsed = self.active_time(s);
        p.elapsed_ms = elapsed.as_millis() as u64;
        p.rate = p.scanned.saturating_mul(1000) / p.elapsed_ms.max(1);
        p
    }
    pub(crate) fn add_scanned(&self, n: u64) {
        if n != 0 {
            self.scanned.fetch_add(n, Ordering::Relaxed);
        }
    }
    pub(crate) fn add_eligible(&self, n: u64) {
        if n != 0 {
            self.eligible.fetch_add(n, Ordering::Relaxed);
        }
    }
    pub(crate) fn add_skipped(&self, n: u64) {
        if n != 0 {
            self.skipped.fetch_add(n, Ordering::Relaxed);
        }
    }
    pub(crate) fn add_read_bytes(&self, n: u64) {
        if n != 0 {
            self.read_bytes.fetch_add(n, Ordering::Relaxed);
        }
    }
    pub(crate) fn add_cache_hits(&self, n: u64) {
        if n != 0 {
            self.cache_hits.fetch_add(n, Ordering::Relaxed);
        }
    }
    fn active_time(&self, s: &State) -> std::time::Duration {
        self.base_elapsed
            + s.paused_at
                .unwrap_or_else(Instant::now)
                .duration_since(self.start)
                .saturating_sub(s.paused_time)
    }
    pub(crate) fn update(&self, f: impl FnOnce(&mut Progress)) {
        f(&mut self.state.lock().unwrap().progress);
    }
    pub(crate) fn issue(&self, path: impl std::fmt::Display, reason: impl std::fmt::Display) {
        let mut s = self.state.lock().unwrap();
        s.progress.errors += 1;
        if s.issues.len() < 100 {
            s.issues.push(format!("{path} · {reason}"));
        }
    }
    pub(crate) fn issues(&self) -> Vec<String> {
        self.state.lock().unwrap().issues.clone()
    }
    /// Publish counters, timer origin and checkpoint state together. A pause may
    /// arrive while switching phases: finish publishing before observing the gate.
    pub(crate) fn begin_stage(
        &self,
        stage: Stage,
        total: usize,
        resumed: Option<StageStart>,
        publish: impl FnOnce(StageStart),
    ) -> Timer {
        let mut s = self.state.lock().unwrap();
        let start = resumed.unwrap_or_else(|| StageStart {
            at: self.active_time(&s),
            hits: self.cache_hits.load(Ordering::Relaxed),
            read_bytes: self.read_bytes.load(Ordering::Relaxed),
        });
        s.progress.stage = stage;
        s.progress.total = total as u64;
        if resumed.is_none() {
            s.progress.done = 0;
        }
        publish(start);
        self.changed.notify_all();
        Timer {
            start,
            stage,
            total: total as u64,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct StageStart {
    pub at: Duration,
    pub hits: u64,
    pub read_bytes: u64,
}
pub(crate) struct Timer {
    start: StageStart,
    stage: Stage,
    total: u64,
}
impl Timer {
    pub fn finish(self, control: &Control, output: usize) -> StageStats {
        let s = control.state.lock().unwrap();
        let p = control.snapshot_locked(&s);
        StageStats {
            stage: self.stage,
            input: if self.stage == Stage::Enumerate {
                p.scanned
            } else {
                self.total
            },
            output: output as u64,
            elapsed_ms: control
                .active_time(&s)
                .saturating_sub(self.start.at)
                .as_secs_f64()
                * 1000.,
            hits: p.cache_hits.saturating_sub(self.start.hits),
            read_bytes: p.read_bytes.saturating_sub(self.start.read_bytes),
        }
    }
}

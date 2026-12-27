use crate::{model::*, platform};
use rayon::ThreadPool;
use std::{
    borrow::Cow,
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
};

#[derive(Clone)]
pub(crate) struct DirJob {
    pub fs_dir: String,
    pub display_dir: String,
}

pub(crate) struct EnumLive {
    pub pending: Vec<DirJob>,
    pub in_flight: Vec<DirJob>,
    pub files: Vec<FileItem>,
    pub drained: bool,
    pub aborted: bool,
    pub error: Option<String>,
}
impl EnumLive {
    pub fn new(pending: Vec<DirJob>, files: Vec<FileItem>) -> Self {
        Self {
            pending,
            in_flight: Vec::new(),
            files,
            drained: false,
            aborted: false,
            error: None,
        }
    }
    pub fn pending_paths(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.in_flight.len() + self.pending.len());
        out.extend(self.in_flight.iter().map(|d| d.fs_dir.clone()));
        out.extend(self.pending.iter().map(|d| d.fs_dir.clone()));
        out
    }
}

pub(crate) fn dir_job_from_fs(fs_dir: String) -> DirJob {
    let display_dir = platform::display_path(Path::new(&fs_dir));
    DirJob {
        fs_dir,
        display_dir,
    }
}

pub(crate) fn roots(options: &Options, control: &Control) -> Result<Vec<PathBuf>, String> {
    let mut paths = vec![];
    for path in &options.roots {
        control.allow_partial(control.check_cancelled())?;
        let result = (|| {
            if !path.is_absolute() {
                return Err("需要绝对目录路径".to_string());
            }
            let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            if !meta.is_dir() || (path.parent().is_some() && platform::special(&meta)) {
                return Err("请指定普通目录，不能使用文件、联接或系统目录".into());
            }
            let real = path.canonicalize().map_err(|e| e.to_string())?;
            if real.to_str().is_none() {
                return Err("无法表示的目录名称".into());
            }
            Ok(real)
        })();
        match result {
            Ok(path) => paths.push(path),
            Err(msg) => control.issue(path.display(), msg),
        }
    }
    paths.sort();
    // Walk the parent only once even if a nested folder was also selected.
    let mut unique: Vec<PathBuf> = vec![];
    for path in paths {
        if !unique.iter().any(|root| path.starts_with(root)) {
            unique.push(path)
        }
    }
    if unique.is_empty() {
        return Err(control
            .issues()
            .into_iter()
            .next()
            .unwrap_or_else(|| "没有可读取的扫描目录".into()));
    }
    Ok(unique)
}

fn extensions(rules: &[String]) -> HashSet<String> {
    rules
        .iter()
        .map(|s| {
            s.trim()
                .trim_start_matches("*.")
                .trim_start_matches('.')
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn lower(path: &str) -> String {
    path.trim()
        .trim_end_matches(['\\', '/'])
        .replace('/', "\\")
        .to_lowercase()
}

fn ascii_lower_into<'a>(s: &str, buf: &'a mut [u8]) -> Option<&'a str> {
    if !s.is_ascii() || s.len() > buf.len() {
        return None;
    }
    for (dst, &b) in buf.iter_mut().zip(s.as_bytes()) {
        *dst = b.to_ascii_lowercase();
    }
    // SAFETY: ASCII bytes lowercased remain valid UTF-8.
    Some(unsafe { std::str::from_utf8_unchecked(&buf[..s.len()]) })
}

struct FilterRules {
    includes: HashSet<String>,
    excludes: HashSet<String>,
    dirs: HashSet<String>,
    path_rules: bool,
    private: [String; 4],
    check_private: bool,
    min_bytes: u64,
    max_bytes: u64,
    similar: bool,
    kinds: Vec<Kind>,
    has_video: bool,
}

impl FilterRules {
    fn new(roots: &[PathBuf], options: &Options, cache_path: &Path, has_video: bool) -> Self {
        let includes = extensions(&options.includes);
        let excludes = extensions(&options.excludes);
        let dirs: HashSet<_> = options
            .excluded_dirs
            .iter()
            .map(|s| lower(s))
            .filter(|s| !s.is_empty())
            .collect();
        let path_rules = dirs.iter().any(|s| s.contains('\\'));
        let cache = cache_path
            .canonicalize()
            .unwrap_or_else(|_| cache_path.to_owned());
        let check_private = roots.iter().any(|r| cache.starts_with(r));
        let db = platform::display_path(&cache);
        let private = [
            db.clone(),
            format!("{db}-wal"),
            format!("{db}-shm"),
            format!("{db}-journal"),
        ];
        Self {
            includes,
            excludes,
            dirs,
            path_rules,
            private,
            check_private,
            min_bytes: options.min_bytes,
            max_bytes: options.max_bytes,
            similar: options.mode == Mode::Similar,
            kinds: options.kinds.clone(),
            has_video,
        }
    }

    #[inline]
    fn size_allowed(&self, size: u64) -> bool {
        size != 0 && size >= self.min_bytes && (self.max_bytes == 0 || size <= self.max_bytes)
    }

    #[inline]
    fn dir_excluded(&self, name: &str, display_path: &str) -> bool {
        if self.dirs.is_empty() {
            return false;
        }
        let mut buf = [0_u8; 64];
        let matched_name = if let Some(s) = ascii_lower_into(name, &mut buf) {
            self.dirs.contains(s)
        } else {
            self.dirs.contains(&name.to_lowercase())
        };
        matched_name || (self.path_rules && self.dirs.contains(&lower(display_path)))
    }

    #[inline]
    fn classify_allowed(&self, name: &str) -> Option<Kind> {
        let ext_raw = name
            .rsplit_once('.')
            .filter(|(stem, _)| !stem.is_empty())
            .map_or("", |(_, ext)| ext);
        let mut buf = [0_u8; 32];
        let ext: Cow<'_, str> = if let Some(s) = ascii_lower_into(ext_raw, &mut buf) {
            Cow::Borrowed(s)
        } else {
            Cow::Owned(ext_raw.to_ascii_lowercase())
        };
        let ext_str = ext.as_ref();
        let kind = Kind::classify(ext_str);
        if (!self.includes.is_empty() && !self.includes.contains(ext_str))
            || self.excludes.contains(ext_str)
            || (self.similar
                && (kind == Kind::Other
                    || !self.kinds.contains(&kind)
                    || (kind == Kind::Video && !self.has_video)))
        {
            return None;
        }
        Some(kind)
    }

    #[inline]
    fn is_private(&self, display: &str) -> bool {
        self.check_private && self.private.iter().any(|p| display.eq_ignore_ascii_case(p))
    }
}

/// A restored queue is not evidence that a directory is still safe to visit.
/// Check directory identity and all ancestor filters once per distinct path.
pub(crate) fn validate_resume_paths<'a>(
    options: &Options,
    db_path: &Path,
    pending_dirs: &[String],
    files: impl Iterator<Item = &'a str>,
    control: &Control,
) -> Result<(), String> {
    let current = roots(options, control)?;
    let rules = FilterRules::new(&current, options, db_path, true);
    let roots: Vec<_> = current
        .iter()
        .map(|r| PathBuf::from(platform::display_path(r)))
        .collect();
    let mut checked = HashSet::<PathBuf>::new();
    let mut verify_dir = |dir: &Path| -> Result<(), String> {
        if checked.contains(dir) {
            return Ok(());
        }
        let root = roots
            .iter()
            .find(|r| dir.starts_with(r))
            .ok_or_else(|| format!("存档路径已超出当前扫描范围 · {}", dir.display()))?;
        let mut parent = root.clone();
        let parts = dir.strip_prefix(root).map_err(|_| "目录范围无效")?;
        // Check from the selected root down, so a replaced parent cannot
        // redirect even a metadata lookup to a different directory.
        for part in std::iter::once(None).chain(parts.iter().map(Some)) {
            if let Some(component) = part {
                parent.push(component);
            }
            if checked.contains(&parent) {
                continue;
            }
            let meta = fs::symlink_metadata(&parent)
                .map_err(|e| format!("无法复核存档目录 · {} · {e}", parent.display()))?;
            let name = parent.file_name().and_then(|v| v.to_str()).unwrap_or("");
            if !meta.is_dir()
                || (parent.parent().is_some() && platform::special(&meta))
                || rules.dir_excluded(name, &platform::display_path(&parent))
            {
                return Err(format!(
                    "目录已变化、为联接或已排除，请重新扫描 · {}",
                    parent.display()
                ));
            }
            checked.insert(parent.clone());
        }
        Ok(())
    };
    for raw in pending_dirs {
        control.allow_partial(control.check())?;
        verify_dir(&platform::archive_path(raw)?)?;
    }
    for raw in files {
        control.allow_partial(control.check())?;
        let file = platform::archive_path(raw)?;
        verify_dir(file.parent().ok_or("存档文件缺少所在目录")?)?;
        let name = file
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("存档文件名无效")?;
        if rules.classify_allowed(name).is_none() || rules.is_private(raw) {
            return Err(format!("存档文件已被当前规则排除 · {raw}"));
        }
    }
    Ok(())
}

pub(crate) fn initial_jobs(
    roots: &[PathBuf],
    options: &Options,
    control: &Control,
) -> Result<Vec<DirJob>, String> {
    let dirs: HashSet<_> = options
        .excluded_dirs
        .iter()
        .map(|s| lower(s))
        .filter(|s| !s.is_empty())
        .collect();
    let path_rules = dirs.iter().any(|s| s.contains('\\'));
    let mut initial = Vec::with_capacity(roots.len());
    for root in roots {
        control.check_cancelled()?;
        let display_dir = platform::display_path(root);
        let root_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let mut buf = [0_u8; 64];
        let matched = if let Some(s) = ascii_lower_into(root_name, &mut buf) {
            dirs.contains(s)
        } else {
            dirs.contains(&root_name.to_lowercase())
        };
        if !dirs.is_empty() && (matched || (path_rules && dirs.contains(&lower(&display_dir)))) {
            control.add_skipped(1);
            continue;
        }
        initial.push(DirJob {
            fs_dir: root.to_string_lossy().into_owned(),
            display_dir,
        });
    }
    Ok(initial)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_with_checkpoint(
    roots: &[PathBuf],
    options: &Options,
    control: &Control,
    cache_path: &Path,
    has_video: bool,
    pool: &ThreadPool,
    live: Option<&Arc<Mutex<EnumLive>>>,
) -> Result<Vec<FileItem>, String> {
    let rules = FilterRules::new(roots, options, cache_path, has_video);
    #[cfg(windows)]
    {
        collect_windows(roots, options, &rules, control, pool, live)
    }
    #[cfg(not(windows))]
    {
        let _ = (options, pool, live);
        collect_walkdir(roots, &rules, control)
    }
}

#[cfg(windows)]
fn collect_windows(
    roots: &[PathBuf],
    options: &Options,
    rules: &FilterRules,
    control: &Control,
    pool: &ThreadPool,
    live: Option<&Arc<Mutex<EnumLive>>>,
) -> Result<Vec<FileItem>, String> {
    use std::{
        ffi::OsString,
        io,
        os::windows::ffi::{OsStrExt, OsStringExt},
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
            FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
        },
    };

    struct FindHandle(HANDLE);
    impl Drop for FindHandle {
        fn drop(&mut self) {
            // SAFETY: self.0 is a valid handle returned by FindFirstFileExW.
            unsafe {
                FindClose(self.0);
            }
        }
    }

    fn join_win_path(parent: &str, name: &str) -> String {
        let mut s = String::with_capacity(parent.len() + 1 + name.len());
        s.push_str(parent);
        if !parent.ends_with('\\') {
            s.push('\\');
        }
        s.push_str(name);
        s
    }

    struct DirOutcome {
        files: Vec<FileItem>,
        subdirs: Vec<DirJob>,
        scanned: u64,
        skipped: u64,
        eligible: u64,
    }

    fn scan_dir(
        job: &DirJob,
        rules: &FilterRules,
        control: &Control,
    ) -> Result<DirOutcome, String> {
        let mut pattern: Vec<u16> = Vec::with_capacity(job.fs_dir.len() + 3);
        pattern.extend(std::ffi::OsStr::new(&job.fs_dir).encode_wide());
        if !job.fs_dir.ends_with('\\') {
            pattern.push(b'\\' as u16);
        }
        pattern.push(b'*' as u16);
        pattern.push(0);

        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: pattern is NUL-terminated UTF-16 and data is initialized for synchronous fill.
        let handle = unsafe {
            FindFirstFileExW(
                pattern.as_ptr(),
                FindExInfoBasic,
                (&mut data as *mut WIN32_FIND_DATAW).cast(),
                FindExSearchNameMatch,
                std::ptr::null(),
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32) {
                control.issue(&job.display_dir, err);
            }
            return Ok(DirOutcome {
                files: Vec::new(),
                subdirs: Vec::new(),
                scanned: 0,
                skipped: 0,
                eligible: 0,
            });
        }
        let _guard = FindHandle(handle);

        let mut local_files = Vec::new();
        let mut subdirs = Vec::new();
        let mut local_scanned = 0_u64;
        let mut local_skipped = 0_u64;
        let mut local_eligible = 0_u64;
        let mut seen = 0_u32;

        loop {
            if seen & 63 == 0 {
                control.check()?;
            }
            seen = seen.wrapping_add(1);

            let name_len = data
                .cFileName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cFileName.len());
            let name_w = &data.cFileName[..name_len];
            // Skip "." and ".." directly in UTF-16 without allocating.
            let is_dot = (name_len == 1 && name_w[0] == b'.' as u16)
                || (name_len == 2 && name_w[0] == b'.' as u16 && name_w[1] == b'.' as u16);
            if !is_dot {
                let attrs = data.dwFileAttributes;
                let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                let is_reparse = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
                let os_name = OsString::from_wide(name_w);
                match os_name.to_str() {
                    None => {
                        if !is_dir {
                            local_scanned += 1;
                        }
                        local_skipped += 1;
                    }
                    Some(name) => {
                        if is_dir {
                            if is_reparse || platform::special_attrs(attrs) {
                                local_skipped += 1;
                            } else {
                                let display_child = join_win_path(&job.display_dir, name);
                                if rules.dir_excluded(name, &display_child) {
                                    local_skipped += 1;
                                } else {
                                    let fs_child = join_win_path(&job.fs_dir, name);
                                    subdirs.push(DirJob {
                                        fs_dir: fs_child,
                                        display_dir: display_child,
                                    });
                                }
                            }
                        } else {
                            local_scanned += 1;
                            let size =
                                ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                            if is_reparse
                                || platform::special_attrs(attrs)
                                || attrs & FILE_ATTRIBUTE_DEVICE != 0
                                || !rules.size_allowed(size)
                            {
                                local_skipped += 1;
                            } else if let Some(kind) = rules.classify_allowed(name) {
                                let display = join_win_path(&job.display_dir, name);
                                if rules.is_private(&display) {
                                    local_skipped += 1;
                                } else {
                                    let mtime = ((data.ftLastWriteTime.dwHighDateTime as u64)
                                        << 32)
                                        | (data.ftLastWriteTime.dwLowDateTime as u64);
                                    local_files.push(FileItem {
                                        id: 0,
                                        path: display,
                                        size,
                                        modified: platform::millis_from_mtime(mtime),
                                        kind,
                                        width: 0,
                                        height: 0,
                                        similarity: 100.,
                                        stamp: Stamp {
                                            mtime,
                                            identity: String::new(),
                                        },
                                        full: None,
                                    });
                                    local_eligible += 1;
                                }
                            } else {
                                local_skipped += 1;
                            }
                        }
                    }
                }
            }

            // SAFETY: handle is valid and data is writable for the duration of the call.
            if unsafe { FindNextFileW(handle, &mut data) } == 0 {
                record_find_error(control, &job.display_dir, io::Error::last_os_error());
                break;
            }
        }

        Ok(DirOutcome {
            files: local_files,
            subdirs,
            scanned: local_scanned,
            skipped: local_skipped,
            eligible: local_eligible,
        })
    }

    let owned_live;
    let state = match live {
        Some(l) => l,
        None => {
            let init = initial_jobs(roots, options, control)?;
            owned_live = Arc::new(Mutex::new(EnumLive::new(
                init.into_iter().rev().collect(),
                Vec::new(),
            )));
            &owned_live
        }
    };
    let notify = Condvar::new();

    if pool.current_num_threads() == 1 {
        loop {
            control.check()?;
            let job = {
                let mut g = state.lock().unwrap();
                let Some(job) = g.pending.pop() else {
                    break;
                };
                g.in_flight.push(job.clone());
                job
            };
            let outcome = scan_dir(&job, rules, control)?;
            // Lock order matches checkpoint capture: Control.state -> EnumLive.
            control.commit(|_| {
                let mut g = state.lock().unwrap();
                if let Some(pos) = g.in_flight.iter().position(|d| d.fs_dir == job.fs_dir) {
                    g.in_flight.swap_remove(pos);
                }
                g.files.extend(outcome.files);
                // Preserve DFS order identical to walkdir.
                g.pending.extend(outcome.subdirs.into_iter().rev());
                control.add_scanned(outcome.scanned);
                control.add_skipped(outcome.skipped);
                control.add_eligible(outcome.eligible);
            })?;
        }
    } else {
        let workers = pool.current_num_threads();
        pool.scope(|s| {
            for _ in 0..workers {
                let notify_ref = &notify;
                s.spawn(move |_| loop {
                    let job = {
                        let mut g = state.lock().unwrap();
                        loop {
                            if g.aborted || control.cancelled() {
                                return;
                            }
                            if let Some(job) = g.pending.pop() {
                                g.in_flight.push(job.clone());
                                break job;
                            }
                            if g.in_flight.is_empty() {
                                notify_ref.notify_all();
                                return;
                            }
                            g = notify_ref.wait(g).unwrap();
                        }
                    };
                    match scan_dir(&job, rules, control) {
                        Ok(outcome) => {
                            let res = control.commit(|_| {
                                let mut g = state.lock().unwrap();
                                if let Some(pos) =
                                    g.in_flight.iter().position(|d| d.fs_dir == job.fs_dir)
                                {
                                    g.in_flight.swap_remove(pos);
                                }
                                g.files.extend(outcome.files);
                                g.pending.extend(outcome.subdirs);
                                control.add_scanned(outcome.scanned);
                                control.add_skipped(outcome.skipped);
                                control.add_eligible(outcome.eligible);
                                notify_ref.notify_all();
                            });
                            if let Err(e) = res {
                                let mut g = state.lock().unwrap();
                                g.aborted = true;
                                g.error.get_or_insert(e);
                                notify_ref.notify_all();
                                return;
                            }
                        }
                        Err(e) => {
                            let mut g = state.lock().unwrap();
                            g.aborted = true;
                            g.error.get_or_insert(e);
                            notify_ref.notify_all();
                            return;
                        }
                    }
                });
            }
        });
        if let Some(e) = state.lock().unwrap().error.take() {
            return Err(e);
        }
        // Never wait for resume with the enumeration lock held. A snapshot
        // acquires Control.state first and then the enumeration lock.
        control.check()?;
    }

    let mut output = {
        let mut g = state.lock().unwrap();
        g.drained = true;
        std::mem::take(&mut g.files)
    };
    if output.len() > u32::MAX as usize {
        return Err("文件数量超出上限".into());
    }
    for (idx, item) in output.iter_mut().enumerate() {
        item.id = idx as u32;
    }
    Ok(output)
}

#[cfg(windows)]
fn record_find_error(control: &Control, path: &str, error: std::io::Error) {
    use windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES;
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        control.issue(path, error);
    }
}

#[cfg(all(test, windows))]
#[test]
fn windows_enumeration_only_treats_end_of_directory_as_success() {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES};
    let ctl = Control::default();
    for (code, count) in [(ERROR_NO_MORE_FILES, 0), (ERROR_ACCESS_DENIED, 1)] {
        record_find_error(
            &ctl,
            "sandbox",
            std::io::Error::from_raw_os_error(code as i32),
        );
        assert_eq!(ctl.snapshot().errors, count);
    }
}

#[cfg(not(windows))]
fn collect_walkdir(
    roots: &[PathBuf],
    rules: &FilterRules,
    control: &Control,
) -> Result<Vec<FileItem>, String> {
    use walkdir::WalkDir;
    let mut output = vec![];
    for root in roots {
        let mut walker = WalkDir::new(root)
            .follow_links(false)
            .follow_root_links(false)
            .into_iter();
        while let Some(entry) = walker.next() {
            control.check()?;
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    control.issue("目录遍历", e);
                    continue;
                }
            };
            let path = entry.path();
            let is_dir = entry.file_type().is_dir();
            if !is_dir {
                control.add_scanned(1);
            }
            let Some(name) = entry.file_name().to_str() else {
                if is_dir {
                    walker.skip_current_dir();
                }
                control.add_skipped(1);
                continue;
            };
            if entry.file_type().is_symlink() || path.to_str().is_none() {
                if is_dir {
                    walker.skip_current_dir();
                }
                control.add_skipped(1);
                continue;
            }
            if is_dir && rules.dir_excluded(name, &platform::display_path(path)) {
                walker.skip_current_dir();
                control.add_skipped(1);
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(e) => {
                    control.issue(path.display(), e);
                    if is_dir {
                        walker.skip_current_dir();
                    }
                    continue;
                }
            };
            if path.parent().is_some() && platform::special(&meta) {
                if is_dir {
                    walker.skip_current_dir();
                }
                control.add_skipped(1);
                continue;
            }
            if is_dir {
                continue;
            }
            let size = meta.len();
            if !meta.is_file() || !rules.size_allowed(size) {
                control.add_skipped(1);
                continue;
            }
            let Some(kind) = rules.classify_allowed(name) else {
                control.add_skipped(1);
                continue;
            };
            let display = platform::display_path(path);
            if rules.is_private(&display) {
                control.add_skipped(1);
                continue;
            }
            output.push(FileItem {
                id: output.len().try_into().map_err(|_| "文件数量超出上限")?,
                path: display,
                size,
                modified: platform::millis(&meta),
                kind,
                width: 0,
                height: 0,
                similarity: 100.,
                stamp: Stamp {
                    mtime: platform::mtime(&meta),
                    identity: String::new(),
                },
                full: None,
            });
            control.add_eligible(1);
        }
    }
    Ok(output)
}

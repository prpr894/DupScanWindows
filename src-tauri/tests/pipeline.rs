use dupscan::*;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Once},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn sandbox() -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join(".sandbox_testdata");
    assert!(path.join("generate.py").is_file());
    path
}
fn fixtures() -> PathBuf {
    static READY: Once = Once::new();
    let root = sandbox();
    READY.call_once(|| {
        if !root.join("cases/exact/hidden-change.bin").exists()
            || !root.join("cases/media/d-edited.rs").exists()
        {
            assert!(Command::new("python")
                .arg(root.join("generate.py"))
                .arg("cases")
                .status()
                .unwrap()
                .success())
        }
    });
    root.join("cases")
}
fn space(name: &str) -> PathBuf {
    let p = sandbox().join("runs").join(format!(
        "{name}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&p).unwrap();
    p
}
fn options(root: PathBuf) -> Options {
    Options {
        roots: vec![root],
        disk: Disk::Ssd,
        workers: 4,
        ..Default::default()
    }
}
fn run(options: &Options, db: &Path) -> Report {
    scan(options, &db.join("cache.sqlite"), None, &Control::default()).unwrap()
}
fn pair(name: &str) -> (PathBuf, Options) {
    let base = space(name);
    let dir = base.join("scan");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("first.txt"), b"two files").unwrap();
    fs::write(dir.join("second.txt"), b"two files").unwrap();
    (base, options(dir))
}

#[test]
fn funnel_middle_and_unsampled_changes_long_paths_and_nested_roots() {
    let base = space("funnel");
    let root = fixtures().join("exact");
    let mut o = options(root.clone());
    o.roots.extend([root.clone(), root.join("甲")]);
    let r = run(&o, &base);
    assert_eq!(r.progress.errors, 0, "{:?}", r.issues);
    assert_eq!(r.progress.scanned, 9);
    assert_eq!(r.progress.skipped, 6);
    assert_eq!(
        r.stages.iter().map(|s| s.output).collect::<Vec<_>>(),
        [8, 7, 6, 5]
    );
    assert_eq!(
        r.stages[2].read_bytes,
        4 * 12288 + 3 * r.groups[1].files[0].size
    );
    assert_eq!(r.stages[3].read_bytes, 3 * (12 * 1024 * 1024 + 13));
    assert_eq!(r.groups.len(), 2);
    assert_eq!(r.groups[0].files.len(), 2);
    assert!(r.groups[0].files.iter().all(|f| !f.path.contains("change")));
    assert!(r.groups[1]
        .files
        .iter()
        .any(|f| f.path.chars().count() > 260));
    assert!(r.groups[1].files.iter().any(|f| f.path.contains("#&")));
    let warm = run(&o, &base);
    assert_eq!(warm.progress.read_bytes, 0);
    assert_eq!(warm.stages[2].hits, 7);
    assert_eq!(warm.stages[3].hits, 3);
    assert_eq!(warm.progress.savings, r.progress.savings);
    o.disk = Disk::Hdd;
    o.min_bytes = 1_000_000;
    o.includes = vec!["*.Bin".into(), ".dat".into()];
    o.excludes = vec!["DAT".into()];
    let filtered = run(&o, &base);
    assert_eq!(filtered.progress.eligible, 3);
    assert!(filtered.groups.is_empty());
    assert_eq!(filtered.workers, 1);
    o.max_bytes = 1;
    assert!(o.validate().is_err());
}

#[test]
fn image_formats_encoding_normalized_edit_score_and_cache() {
    let base = space("media");
    let mut o = options(fixtures().join("media"));
    o.mode = Mode::Similar;
    let report = run(&o, &base);
    eprintln!(
        "media groups {:?}",
        report
            .groups
            .iter()
            .map(|g| (
                g.score,
                g.files
                    .iter()
                    .map(|f| Path::new(&f.path).file_name().unwrap())
                    .collect::<Vec<_>>()
            ))
            .collect::<Vec<_>>()
    );
    assert_eq!(report.progress.errors, 1, "{:?}", report.issues);
    assert!(report.issues[0].contains("corrupt"));
    assert_eq!(report.groups.len(), 3);
    for g in &report.groups {
        assert!(g.files.iter().all(|f| !f.path.contains("unrelated")));
        match g.kind {
            Kind::Image => {
                assert_eq!(g.files.len(), 5);
                assert!(g.score >= 85.);
                let p = preview(&g.files[0]).unwrap();
                assert!(p.image.unwrap().starts_with("data:image/png;base64,"));
                assert!(g.files.iter().all(|f| f.width > 0 && f.height > 0))
            }
            Kind::Text => {
                assert_eq!(g.files.len(), 4);
                assert!((g.score - 95.).abs() < 0.001);
                let p = preview(g.files.iter().find(|f| f.path.ends_with("log")).unwrap()).unwrap();
                assert_eq!(p.format, "GBK");
                assert!(p.truncated);
                assert!(!p.text.unwrap().contains('\r'));
            }
            _ => panic!(),
        }
    }
    let hit = run(&o, &base);
    assert_eq!(hit.stages[1].hits, 16);
    o.threshold = 100;
    o.kinds = vec![Kind::Text];
    let hit = run(&o, &base);
    assert_eq!(hit.groups.len(), 1);
    assert_eq!(hit.groups[0].files.len(), 3);
    assert_eq!(hit.groups[0].score, 100.);
    assert_eq!(hit.progress.read_bytes, 0);
}

#[test]
fn ffmpeg_unavailable_is_nonfatal() {
    let db = space("no-video");
    let mut o = options(fixtures().join("media"));
    o.mode = Mode::Similar;
    o.kinds = vec![Kind::Video, Kind::Text];
    let r = run(&o, &db);
    assert!(r.warnings.iter().any(|s| s.contains("FFmpeg")));
    assert_eq!(r.groups.len(), 1);
    assert_eq!(r.groups[0].kind, Kind::Text);
}

#[test]
fn video_sample_sequence_when_fixture_installed() {
    let exe = sandbox().join("bin/ffmpeg.exe");
    if !exe.exists() {
        eprintln!("Generate the optional FFmpeg fixture to test decoding");
        return;
    }
    let base = space("video");
    let mut o = options(fixtures().join("video"));
    o.mode = Mode::Similar;
    let first = scan(&o, &base.join("db"), Some(&exe), &Control::default()).unwrap();
    assert_eq!(first.progress.errors, 1, "{:?}", first.issues);
    assert_eq!(first.groups.len(), 1);
    assert_eq!(first.groups[0].files.len(), 2);
    assert!(first.groups[0]
        .files
        .iter()
        .all(|f| !f.path.contains("other.mp4")));
    eprintln!("Video match {:.3}%", first.groups[0].score);
    let hit = scan(&o, &base.join("db"), Some(&exe), &Control::default()).unwrap();
    assert_eq!(hit.progress.cache_hits, 3);
}

#[test]
fn pause_resume_and_cancel_wake_waiters() {
    for resume in [false, true] {
        let (base, options) = pair(if resume { "resume" } else { "pause" });
        let ctl = Arc::new(Control::default());
        ctl.set_paused(true);
        let job = ctl.clone();
        let t = thread::spawn(move || scan(&options, &base.join("db"), None, &job));
        thread::sleep(Duration::from_millis(60));
        assert!(!t.is_finished());
        assert!(ctl.snapshot().paused);
        if resume {
            ctl.set_paused(false);
            assert_eq!(t.join().unwrap().unwrap().groups.len(), 1);
        } else {
            ctl.cancel();
            assert_eq!(t.join().unwrap().unwrap_err(), CANCELLED);
        }
    }
}

#[test]
fn refuses_whole_groups_stale_files_and_missing_survivors() {
    let (base, o) = pair("safe");
    let log = base.join("audit.jsonl");
    let report = run(&o, &base);
    let [a, b] = &report.groups[0].files[..] else {
        panic!()
    };
    let none = HashSet::new();
    for ids in [vec![], vec![a.id, b.id], vec![b.id, b.id], vec![u32::MAX]] {
        assert!(recycle(&report, &none, &ids, &log).is_err());
    }
    assert!(recycle(&report, &HashSet::from([a.id]), &[b.id], &log).is_err());
    let before = fs::metadata(&a.path).unwrap().modified().unwrap();
    fs::write(&a.path, b"different").unwrap();
    fs::File::options()
        .write(true)
        .open(&a.path)
        .unwrap()
        .set_modified(before)
        .unwrap();
    for target in [a, b] {
        let r = recycle(&report, &none, &[target.id], &log).unwrap();
        assert!(!r.entries[0].success);
        assert!(Path::new(&target.path).exists());
    }
    assert_eq!(history(&log).unwrap().len(), 2);
    assert!(run(&o, &base).groups.is_empty());
}

#[test]
fn hard_links_and_system_directories_are_protected() {
    let (base, o) = pair("protection");
    let report = run(&o, &base);
    let a = &report.groups[0].files[0];
    fs::hard_link(&a.path, o.roots[0].join("link.txt")).unwrap();
    let r = recycle(&report, &HashSet::new(), &[a.id], &base.join("log")).unwrap();
    assert!(!r.entries[0].success);
    let report = run(&o, &base);
    assert!(report.groups.is_empty());
    assert_eq!(report.progress.skipped, 2);
    let fake = o.roots[0].join("Windows");
    fs::create_dir_all(&fake).unwrap();
    fs::write(fake.join("guard.txt"), b"two files").unwrap();
    let mut adjusted = o.clone();
    adjusted.excluded_dirs.clear();
    let report = run(&adjusted, &base);
    let target = report.groups[0]
        .files
        .iter()
        .find(|f| f.path.ends_with("guard.txt"))
        .unwrap();
    let r = recycle(&report, &HashSet::new(), &[target.id], &base.join("log")).unwrap();
    assert!(!r.entries[0].success);
    assert!(r.entries[0].message.contains("系统"));
}

#[cfg(windows)]
#[test]
fn junction_loop_and_sharing_violation_do_not_abort() {
    use std::os::windows::fs::OpenOptionsExt;
    let (base, o) = pair("junction");
    let dir = &o.roots[0];
    let junction = dir.join("junction");
    assert!(Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command",
        "New-Item -ItemType Junction -Path $env:DUPSCAN_LINK -Target $env:DUPSCAN_ROOT -ErrorAction Stop | Out-Null"])
        .env("DUPSCAN_LINK",&junction).env("DUPSCAN_ROOT",dir).status().unwrap().success());
    let busy = dir.join("busy.txt");
    fs::write(&busy, b"two files").unwrap();
    let _exclusive = fs::File::options()
        .share_mode(0)
        .read(true)
        .open(&busy)
        .unwrap();
    let r = run(&o, &base);
    assert_eq!(r.progress.errors, 1, "{:?}", r.issues);
    assert!(r.progress.skipped >= 1);
    assert_eq!(r.groups.len(), 1);
    assert_eq!(r.groups[0].files.len(), 2);
    fs::remove_dir(junction).unwrap();
}

#[test]
fn cache_failure_reports_notice_and_scan_continues() {
    let (dir, o) = pair("db-fallback");
    let r = scan(&o, &dir, None, &Control::default()).unwrap();
    assert_eq!(r.groups.len(), 1);
    assert_eq!(r.warnings.len(), 1);
    assert!(scan(&Options::default(), &dir, None, &Control::default()).is_err());
}

#[test]
fn exact_sample_boundaries_small_files_and_three_windows() {
    let base = space("windows");
    let dir = base.join("data");
    fs::create_dir(&dir).unwrap();
    for size in [1usize, 4095, 4096, 12287, 12288, 12289, 40001] {
        let bytes = vec![1; size];
        for suffix in ["first", "second"] {
            fs::write(dir.join(format!("{size}-{suffix}")), &bytes).unwrap()
        }
        let mut changes = vec![0, size / 2, size - 1];
        if size > 12288 {
            changes.extend([
                4095,
                (size - 4096) / 2,
                (size - 4096) / 2 + 4095,
                size - 4096,
            ]);
        }
        for change in changes {
            let mut alt = bytes.clone();
            alt[change] ^= 0xff;
            fs::write(dir.join(format!("{size}-{change}")), alt).unwrap();
        }
    }
    let r = run(&options(dir), &base);
    assert_eq!(r.groups.len(), 7);
    assert_eq!(r.stages[2].output, 14);
    assert_eq!(r.stages[3].read_bytes, 2 * (12289 + 40001));
    assert!(r.groups.iter().all(|g| g.files.len() == 2));
}

#[test]
fn multiple_independent_roots_and_filter_precedence() {
    let base = space("filters");
    let a = base.join("first");
    let b = base.join("second");
    let sub = b.join("ignore");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&sub).unwrap();
    for dir in [&a, &b, &sub] {
        for (name, data) in [
            ("same.TXT", "abcd"),
            ("other.md", "abcd"),
            ("tiny.txt", "a"),
            ("large.txt", "hello"),
        ] {
            fs::write(dir.join(name), data).unwrap();
        }
    }
    let mut o = options(a);
    o.roots.push(b);
    o.roots.push(base.join("missing-root"));
    o.includes = vec!["txt".into(), "*.md".into()];
    o.excludes = vec![".Md".into()];
    o.excluded_dirs = vec![sub.to_string_lossy().into_owned()];
    o.min_bytes = 4;
    o.max_bytes = 4;
    let report = run(&o, &base);
    assert_eq!(report.progress.errors, 1);
    assert_eq!(report.progress.eligible, 2);
    assert_eq!(report.groups.len(), 1);
    assert_eq!(report.groups[0].savings, 4);
}

#[test]
fn cache_is_shared_across_modes_without_storing_plaintext() {
    let (base, mut options) = pair("both");
    let original = run(&options, &base);
    assert_eq!(original.groups.len(), 1);
    options.mode = Mode::Similar;
    options.kinds = vec![Kind::Text];
    assert_eq!(run(&options, &base).progress.cache_hits, 0);
    assert_eq!(run(&options, &base).progress.cache_hits, 2);
    options.mode = Mode::Exact;
    assert_eq!(run(&options, &base).progress.cache_hits, 2);
    let data = fs::read(base.join("cache.sqlite")).unwrap();
    assert!(!data.windows(b"two files".len()).any(|s| s == b"two files"));
}

#[test]
fn image_color_guard_and_similarity_threshold() {
    let base = space("solid");
    let dir = base.join("files");
    fs::create_dir(&dir).unwrap();
    for (name, col) in [
        ("red-1", [255u8, 0, 0]),
        ("red-2", [255, 0, 0]),
        ("blue", [0, 0, 255]),
    ] {
        let frame = image::RgbImage::from_pixel(60, 40, image::Rgb(col));
        frame.save(dir.join(format!("{name}.png"))).unwrap();
    }
    let mut o = options(dir);
    o.mode = Mode::Similar;
    o.kinds = vec![Kind::Image];
    o.threshold = 50;
    let report = run(&o, &base);
    assert_eq!(report.groups.len(), 1);
    assert_eq!(report.groups[0].files.len(), 2);
    assert_eq!(report.groups[0].score, 100.);
    assert!(report.groups[0]
        .files
        .iter()
        .all(|f| !f.path.ends_with("blue.png")));
    o.roots = vec![fixtures().join("media")];
    o.threshold = 99;
    let report = run(&o, &base);
    assert!(report.groups.iter().all(|g| g.score >= 99.));
    assert!(report
        .groups
        .iter()
        .flat_map(|g| g.files.iter())
        .all(|f| f.similarity >= 99.));
}

#[cfg(windows)]
#[test]
fn readonly_system_and_replaced_files_are_never_recycled() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        SetFileAttributesW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM,
    };
    let (base, o) = pair("attrs");
    let file = o.roots[0].join("first.txt");
    let name: Vec<u16> = file
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attr = |value| assert_ne!(unsafe { SetFileAttributesW(name.as_ptr(), value) }, 0);
    attr(FILE_ATTRIBUTE_SYSTEM);
    let system = run(&o, &base);
    assert_eq!(system.progress.skipped, 1);
    assert!(system.groups.is_empty());
    attr(FILE_ATTRIBUTE_READONLY);
    let readonly = run(&o, &base);
    let target = &readonly.groups[0].files[0];
    let r = recycle(&readonly, &HashSet::new(), &[target.id], &base.join("log")).unwrap();
    assert!(!r.entries[0].success);
    assert!(file.exists());
    attr(FILE_ATTRIBUTE_NORMAL);
    let before = run(&o, &base);
    let mtime = fs::metadata(&file).unwrap().modified().unwrap();
    fs::rename(&file, base.join("original.txt")).unwrap();
    fs::write(&file, b"two files").unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let r = recycle(
        &before,
        &HashSet::new(),
        &[before.groups[0].files[0].id],
        &base.join("log"),
    )
    .unwrap();
    assert!(!r.entries[0].success);
    assert!(file.exists());
}

#[test]
fn long_text_limit_and_invalid_inputs_are_explicit() {
    let (base, mut o) = pair("limit");
    fs::write(o.roots[0].join("large.txt"), vec![b'a'; 1024 * 1024 + 1]).unwrap();
    fs::write(o.roots[0].join("binary.txt"), b"zero\0inside").unwrap();
    o.mode = Mode::Similar;
    o.kinds = vec![Kind::Text];
    let r = run(&o, &base);
    assert_eq!(r.progress.errors, 2);
    assert_eq!(r.groups.len(), 1);
    o.threshold = 101;
    assert!(o.validate().is_err());
    o.threshold = 90;
    o.kinds.clear();
    assert!(o.validate().is_err());
    o.mode = Mode::Exact;
    o.workers = 99;
    assert!(o.validate().is_err());
}

/// Wait for the first published group, not merely for a fingerprint candidate.
/// Ordering the two roots keeps the small pair first even on unsorted file systems.
fn interrupt_after_match(mode: Mode, discard: bool, paused: bool) {
    let base = space("interrupt");
    let first = base.join("a");
    let rest = base.join("b");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&rest).unwrap();
    let content = "已校验的样本";
    for name in ["one.txt", "two.txt"] {
        fs::write(first.join(name), content).unwrap();
    }
    if mode == Mode::Exact {
        // Make sure an interrupted L3 contains other entries whose L2 fingerprints match.
        for i in 0..8 {
            fs::File::create(rest.join(format!("{i}.bin")))
                .unwrap()
                .set_len(2 * 1024 * 1024)
                .unwrap();
        }
    } else {
        let text = "abcd".repeat(40000);
        fs::write(rest.join("slow-a.txt"), format!("1{text}1")).unwrap();
        fs::write(rest.join("slow-b.txt"), format!("2{text}2")).unwrap();
    }
    let options = Options {
        roots: vec![rest, first],
        mode,
        kinds: vec![Kind::Text],
        disk: Disk::Hdd,
        ..Default::default()
    };
    let ctl = Arc::new(Control::default());
    let gate = ctl.clone();
    let db = base.join("cache.sqlite");
    let worker = thread::spawn(move || scan(&options, &db, None, &gate));
    let start = std::time::Instant::now();
    loop {
        let p = ctl.snapshot();
        if p.groups > 0 && (mode == Mode::Exact || p.done >= 3) {
            break;
        }
        assert!(
            !worker.is_finished() && start.elapsed() < Duration::from_secs(30),
            "scan completed without intermediate results"
        );
        thread::yield_now();
    }
    if paused {
        ctl.set_paused(true);
    }
    let prompt = ctl.request_cancel().unwrap().unwrap();
    let before = ctl.snapshot();
    thread::sleep(Duration::from_millis(25));
    let during = ctl.snapshot();
    if discard {
        ctl.cancel()
    } else {
        ctl.cancel_and_keep()
    }
    let result = worker.join().unwrap();
    assert_eq!(prompt.was_paused, paused);
    assert!(before.paused && during.paused);
    assert_eq!(before.elapsed_ms, during.elapsed_ms);
    assert_eq!(before.done, during.done);
    assert_eq!(before.groups, during.groups);
    assert_eq!(before.savings, during.savings);
    assert_eq!(prompt.groups, 1);
    assert_eq!(prompt.savings, content.len() as u64);
    if discard {
        assert_eq!(result.unwrap_err(), CANCELLED);
        return;
    }
    let r = result.unwrap();
    assert!(r.partial);
    assert_eq!(
        r.progress.stage,
        if mode == Mode::Exact {
            Stage::Full
        } else {
            Stage::Compare
        }
    );
    assert!(!r.progress.paused);
    assert_eq!(r.progress.groups, prompt.groups);
    assert_eq!(r.progress.savings, prompt.savings);
    assert_eq!(r.progress.errors, 0);
    assert_eq!(r.progress.done, during.done);
    assert!(r.progress.done < r.progress.total);
    assert_eq!(r.stages.last().unwrap().output, 2);
    assert_eq!(r.groups.len(), 1);
    let files = &r.groups[0].files;
    assert_eq!(files.len(), 2);
    for f in files {
        assert_eq!(preview(f).unwrap().text.as_deref(), Some(content));
    }
    let both = files.iter().map(|f| f.id).collect::<Vec<_>>();
    assert!(recycle(&r, &HashSet::new(), &both, &base.join("audit")).is_err());
    // Retaining a partial report must not authorize files outside the confirmed
    // groups or bypass the usual checks when a member has since changed.
    assert!(recycle(&r, &HashSet::new(), &[u32::MAX], &base.join("audit")).is_err());
    let changed = &files[1];
    fs::write(&changed.path, "changed after scan").unwrap();
    assert!(preview(changed).is_err());
    let cleanup = recycle(&r, &HashSet::new(), &[changed.id], &base.join("audit")).unwrap();
    assert_eq!(cleanup.entries.len(), 1);
    assert!(!cleanup.entries[0].success);
    assert_eq!(
        fs::read_to_string(&changed.path).unwrap(),
        "changed after scan"
    );
    assert_eq!(fs::read_to_string(&files[0].path).unwrap(), content);
}
#[test]
fn keep_only_full_hash_matches_when_cancelled() {
    interrupt_after_match(Mode::Exact, false, false)
}
#[test]
fn keep_only_finished_similar_matches_from_pause() {
    interrupt_after_match(Mode::Similar, false, true)
}
#[test]
fn discard_confirmed_results_on_request() {
    interrupt_after_match(Mode::Similar, true, false)
}

#[test]
fn cancellation_without_matches_and_after_completion() {
    let (base, o) = pair("cancel-empty");
    let ctl = Control::default();
    ctl.set_paused(true);
    assert!(ctl.request_cancel().unwrap().is_none());
    assert!(ctl.cancelled());
    assert!(!ctl.snapshot().paused);
    assert_eq!(
        scan(&o, &base.join("db"), None, &ctl).unwrap_err(),
        CANCELLED
    );
    let finished = Control::default();
    let r = scan(&o, &base.join("db"), None, &finished).unwrap();
    assert!(!r.partial);
    assert_eq!(r.progress.stage, Stage::Done);
    assert!(finished.request_cancel().is_err());
    assert!(!finished.cancelled());
}

#[test]
fn save_and_load_result_archive_preserves_cleanup_verification() {
    let (base, o) = pair("archive-result");
    let mut report = run(&o, &base);
    // A measured duration from a partial scan that lost one ULP on reload.
    report.stages[0].elapsed_ms = 0.19349999999999998;
    let archive_path = base.join("saved.dsres");
    save_result_file(&archive_path, &o, &report).unwrap();
    let LoadedFile::Result(loaded) = load_archive_file(&archive_path).unwrap() else {
        panic!("expected result archive");
    };
    let (loaded_opts, loaded_report) = loaded.into_parts();
    assert_eq!(loaded_opts.roots, o.roots);
    assert_eq!(
        serde_json::to_value(&loaded_report).unwrap(),
        serde_json::to_value(&report).unwrap()
    );
    assert_eq!(loaded_report.groups.len(), 1);
    assert_eq!(loaded_report.progress.savings, report.progress.savings);
    for f in &loaded_report.groups[0].files {
        assert_eq!(preview(f).unwrap().text.as_deref(), Some("two files"));
    }
    let changed = &loaded_report.groups[0].files[1];
    fs::write(&changed.path, b"modified!").unwrap();
    assert!(preview(changed).is_err());
    let cleanup = recycle(
        &loaded_report,
        &HashSet::new(),
        &[changed.id],
        &base.join("audit.jsonl"),
    )
    .unwrap();
    assert_eq!(cleanup.entries.len(), 1);
    assert!(!cleanup.entries[0].success);

    let bad = base.join("bad.dsres");
    fs::write(&bad, b"not json").unwrap();
    assert!(load_archive_file(&bad).is_err());
}

#[test]
fn save_and_resume_progress_in_exact_and_similar_modes() {
    for mode in [Mode::Exact, Mode::Similar] {
        let base = space(if mode == Mode::Exact {
            "resume-exact"
        } else {
            "resume-similar"
        });
        let first = base.join("a");
        let rest = base.join("b");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&rest).unwrap();
        let content = "断点续扫校验内容";
        for name in ["one.txt", "two.txt"] {
            fs::write(first.join(name), content).unwrap();
        }
        if mode == Mode::Exact {
            for i in 0..8 {
                fs::File::create(rest.join(format!("{i}.bin")))
                    .unwrap()
                    .set_len(2 * 1024 * 1024)
                    .unwrap();
            }
        } else {
            let text = "abcd".repeat(40000);
            fs::write(rest.join("slow-a.txt"), format!("1{text}1")).unwrap();
            fs::write(rest.join("slow-b.txt"), format!("2{text}2")).unwrap();
        }
        let options = Options {
            roots: vec![rest, first],
            mode,
            kinds: vec![Kind::Text],
            disk: Disk::Hdd,
            ..Default::default()
        };
        let ctl = Arc::new(Control::default());
        let hub = Arc::new(CheckpointHub::new(options.clone()));
        let gate = ctl.clone();
        let hub_w = hub.clone();
        let db = base.join("cache.sqlite");
        let opt_w = options.clone();
        let worker = thread::spawn(move || scan_with_hub(&opt_w, &db, None, &gate, Some(&hub_w)));
        let start = std::time::Instant::now();
        loop {
            let p = ctl.snapshot();
            if p.groups > 0 && (mode == Mode::Exact || p.done >= 3) {
                break;
            }
            assert!(
                !worker.is_finished() && start.elapsed() < Duration::from_secs(30),
                "scan completed before pause"
            );
            thread::yield_now();
        }
        ctl.set_paused(true);
        let prog_path = base.join("checkpoint.dsprog");
        let snap = hub.capture(&ctl).unwrap();
        save_progress_file(&prog_path, &snap).unwrap();
        ctl.cancel();
        let _ = worker.join().unwrap();

        // Reload and verify initial paused state, then resume to completion.
        let LoadedFile::Progress(loaded) = load_archive_file(&prog_path).unwrap() else {
            panic!("expected progress archive");
        };
        let ctl_resume = Arc::new(Control::from_checkpoint(&loaded.progress, &loaded.issues));
        assert!(ctl_resume.snapshot().paused);
        let hub_resume = Arc::new(CheckpointHub::from_archive(&loaded));
        let db_resume = base.join("cache.sqlite");
        let gate_r = ctl_resume.clone();
        let hub_r = hub_resume.clone();
        let t_resume = thread::spawn(move || {
            resume_scan_with_hub(loaded, &db_resume, None, &gate_r, Some(&hub_r))
        });
        thread::sleep(Duration::from_millis(40));
        assert!(!t_resume.is_finished());
        ctl_resume.set_paused(false);
        let resumed = t_resume.join().unwrap().unwrap();
        assert!(!resumed.partial);
        assert_eq!(resumed.groups.len(), 2);
        assert_eq!(resumed.progress.groups, 2);
        assert_eq!(
            resumed.progress.savings,
            resumed.groups.iter().map(|g| g.savings).sum::<u64>()
        );

        // Reload again and cancel-and-keep directly from the paused checkpoint.
        let LoadedFile::Progress(loaded_cancel) = load_archive_file(&prog_path).unwrap() else {
            panic!("expected progress archive");
        };
        let ctl_keep = Arc::new(Control::from_checkpoint(
            &loaded_cancel.progress,
            &loaded_cancel.issues,
        ));
        let prompt = ctl_keep.request_cancel().unwrap().unwrap();
        assert_eq!(prompt.groups, 1);
        assert!(prompt.was_paused);
        ctl_keep.cancel_and_keep();
        let kept = resume_scan(loaded_cancel, &base.join("cache.sqlite"), None, &ctl_keep).unwrap();
        assert!(kept.partial);
        assert_eq!(kept.groups.len(), 1);
        assert_eq!(kept.progress.savings, content.len() as u64);
    }
}

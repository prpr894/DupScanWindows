use dupscan::*;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn sandbox(label: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join(".sandbox_testdata");
    assert!(root.join("generate.py").is_file());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = root
        .join("runs")
        .join(format!("checkpoint-{label}-{}-{now}", std::process::id()));
    fs::create_dir_all(&base).unwrap();
    base
}

fn checkpoint(
    base: &Path,
    roots: Vec<PathBuf>,
    mode: Mode,
    when: impl Fn(&Progress) -> bool,
) -> ProgressArchive {
    let options = Options {
        roots,
        mode,
        kinds: vec![Kind::Text],
        disk: Disk::Hdd,
        ..Default::default()
    };
    let db = base.join("cache.sqlite");
    let ctl = Arc::new(Control::default());
    let hub = Arc::new(CheckpointHub::new(options.clone()));
    let gate = ctl.clone();
    let live = hub.clone();
    let worker = thread::spawn(move || scan_with_hub(&options, &db, None, &gate, Some(&live)));
    let start = Instant::now();
    loop {
        let p = ctl.snapshot();
        if when(&p) {
            ctl.set_paused(true);
            break;
        }
        assert!(
            !worker.is_finished() && start.elapsed() < Duration::from_secs(30),
            "missed pause at {p:?}"
        );
        thread::yield_now();
    }
    let paused = hub.capture(&ctl).unwrap();
    ctl.cancel();
    assert_eq!(worker.join().unwrap().unwrap_err(), CANCELLED);
    let file = base.join("checkpoint.dsprog");
    save_progress_file(&file, &paused).unwrap();
    let LoadedFile::Progress(loaded) = load_archive_file(&file).unwrap() else {
        panic!("expected progress");
    };
    assert!(loaded.progress.paused);
    loaded
}

fn resume(base: &Path, saved: &ProgressArchive, keep: bool) -> Result<Report, String> {
    let ctl = Control::from_checkpoint(&saved.progress, &saved.issues);
    if keep {
        assert!(ctl.request_cancel().unwrap().unwrap().was_paused);
        ctl.cancel_and_keep();
    } else {
        ctl.set_paused(false);
    }
    resume_scan(saved.clone(), &base.join("cache.sqlite"), None, &ctl)
}

fn assert_stale(base: &Path, saved: &ProgressArchive, path: &Path) {
    for keep in [false, true] {
        let err = resume(base, saved, keep).unwrap_err();
        assert!(
            err.contains("重新扫描") && err.contains(path.to_str().unwrap()),
            "{err}"
        );
    }
}

#[test]
fn pause_before_first_directory_saves_the_entire_pending_queue() {
    let base = sandbox("initial");
    let samples = base.join("samples");
    fs::create_dir(&samples).unwrap();
    for name in ["one.txt", "two.txt"] {
        fs::write(samples.join(name), "duplicate").unwrap();
    }
    let options = Options {
        roots: vec![samples],
        disk: Disk::Ssd,
        workers: 4,
        ..Default::default()
    };
    let ctl = Arc::new(Control::default());
    ctl.set_paused(true);
    let hub = Arc::new(CheckpointHub::new(options.clone()));
    let db = base.join("cache.sqlite");
    let gate = ctl.clone();
    let live = hub.clone();
    let worker = thread::spawn(move || scan_with_hub(&options, &db, None, &gate, Some(&live)));
    let saved = hub.capture(&ctl).unwrap();
    ctl.cancel();
    assert_eq!(worker.join().unwrap().unwrap_err(), CANCELLED);
    assert_eq!(saved.progress.stage, Stage::Enumerate);
    assert_eq!(saved.progress.scanned, 0);
    let report = resume(&base, &saved, false).unwrap();
    assert_eq!(report.progress.errors, 0);
    assert_eq!(report.groups[0].files.len(), 2);
}

#[test]
fn pausing_on_entry_to_fingerprint_keeps_all_candidates_and_can_be_resaved() {
    let base = sandbox("fingerprint");
    let samples = base.join("samples");
    fs::create_dir(&samples).unwrap();
    for i in 0..1800 {
        fs::write(
            samples.join(format!("sample-{i:04}.txt")),
            "same short text",
        )
        .unwrap();
    }
    let saved = checkpoint(&base, vec![samples], Mode::Similar, |p| {
        p.stage == Stage::Fingerprint
    });
    assert_eq!(saved.progress.total, 1800);
    assert!(saved.progress.done < saved.progress.total);
    assert_eq!(saved.stages.len(), 1);
    assert_eq!(saved.stages[0].stage, Stage::Enumerate);
    let data = serde_json::to_value(&saved).unwrap();
    assert_eq!(data["phase"]["kind"], "fingerprint");
    assert_eq!(data["phase"]["jobs"].as_array().unwrap().len(), 1800);

    let ctl = Arc::new(Control::from_checkpoint(&saved.progress, &saved.issues));
    let hub = Arc::new(CheckpointHub::from_archive(&saved));
    let db = base.join("cache.sqlite");
    let live = hub.clone();
    let gate = ctl.clone();
    let worker = thread::spawn(move || resume_scan_with_hub(saved, &db, None, &gate, Some(&live)));
    let resaved = hub.capture(&ctl).unwrap();
    ctl.cancel();
    assert_eq!(worker.join().unwrap().unwrap_err(), CANCELLED);
    let actual = resume(&base, &resaved, false).unwrap();
    let direct = scan(
        &resaved.options,
        &base.join("direct.sqlite"),
        None,
        &Control::default(),
    )
    .unwrap();
    assert_eq!(actual.progress.errors, 0);
    assert_eq!(actual.groups.len(), 1);
    assert_eq!(actual.groups[0].files.len(), 1800);
    assert_eq!(actual.progress.savings, direct.progress.savings);
    assert_eq!(
        serde_json::to_value(actual.groups).unwrap(),
        serde_json::to_value(direct.groups).unwrap()
    );
    assert_eq!(
        actual.stages.iter().map(|s| s.stage).collect::<Vec<_>>(),
        [Stage::Enumerate, Stage::Fingerprint, Stage::Compare]
    );
}

#[test]
fn full_resume_checks_pending_small_hashes_and_completed_members_before_keep() {
    let base = sandbox("full");
    let first = base.join("a");
    let slow = base.join("b");
    let last = base.join("c");
    for d in [&first, &slow, &last] {
        fs::create_dir(d).unwrap();
    }
    for name in ["one.txt", "two.txt"] {
        fs::write(first.join(name), b"first").unwrap();
        fs::File::create(slow.join(name))
            .unwrap()
            .set_len(8 * 1024 * 1024)
            .unwrap();
        fs::write(last.join(name), b"last").unwrap();
    }
    let saved = checkpoint(
        &base,
        vec![first.clone(), slow, last.clone()],
        Mode::Exact,
        |p| p.stage == Stage::Full && p.groups == 1 && p.read_bytes > 1024 * 1024,
    );
    let data = serde_json::to_value(&saved).unwrap();
    let jobs = data["phase"]["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 6);
    assert_eq!(jobs[0]["done"], true);
    assert_eq!(jobs[4]["done"], false);
    assert!(jobs[4]["cached"]["full"].is_array());
    let resumed = resume(&base, &saved, false).unwrap();
    assert_eq!(resumed.groups.len(), 3);
    assert_eq!(resumed.progress.errors, 0);
    let pending = last.join("one.txt");
    let modified = fs::metadata(&pending).unwrap().modified().unwrap();
    // A replacement with the same length and mtime still has a new file identity.
    fs::rename(&pending, base.join("old.txt")).unwrap();
    fs::write(&pending, b"edit").unwrap();
    fs::File::options()
        .write(true)
        .open(&pending)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_stale(&base, &saved, &pending);
    let confirmed = first.join("one.txt");
    fs::write(&confirmed, b"changed").unwrap();
    assert_stale(&base, &saved, &confirmed);
}

#[test]
fn compare_resume_checks_confirmed_members_even_on_immediate_keep() {
    let base = sandbox("compare");
    let samples = base.join("samples");
    fs::create_dir(&samples).unwrap();
    for i in 0..2 {
        fs::write(samples.join(format!("first-{i}.txt")), "same short text").unwrap();
        let body = "abcd".repeat(40000);
        fs::write(
            samples.join(format!("last-{i}.txt")),
            format!("{i}{body}{i}"),
        )
        .unwrap();
    }
    let saved = checkpoint(&base, vec![samples.clone()], Mode::Similar, |p| {
        p.stage == Stage::Compare && p.groups == 1 && p.done >= 3
    });
    let retained = resume(&base, &saved, true).unwrap();
    assert!(retained.partial);
    assert_eq!(retained.groups[0].files.len(), 2);
    let confirmed = samples.join("first-0.txt");
    fs::write(&confirmed, b"changed").unwrap();
    assert_stale(&base, &saved, &confirmed);
}

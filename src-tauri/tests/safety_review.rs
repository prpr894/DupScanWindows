use dupscan::*;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn sandbox(label: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join(".sandbox_testdata");
    assert!(root.join("generate.py").is_file());
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = root.join(format!("safety-{label}-{stamp}"));
    fs::create_dir(&dir).unwrap();
    assert!(dir
        .canonicalize()
        .unwrap()
        .starts_with(root.canonicalize().unwrap()));
    dir
}

fn pairs(label: &str) -> (PathBuf, Options, Report) {
    let dir = sandbox(label);
    let root = dir.join("scan");
    fs::create_dir(&root).unwrap();
    for (i, bytes) in ["aaaa", "aaaa", "bbbb", "bbbb"].iter().enumerate() {
        fs::write(root.join(format!("{i}.txt")), bytes).unwrap();
    }
    let options = Options {
        roots: vec![root],
        disk: Disk::Hdd,
        ..Default::default()
    };
    let report = scan(&options, &dir.join("db"), None, &Control::default()).unwrap();
    assert_eq!(report.groups.len(), 2);
    (dir, options, report)
}

#[test]
fn atomic_result_saves_never_overwrite_sibling_files_even_on_failure() {
    let (dir, opts, report) = pairs("atomic");
    let output = dir.join("results.dsres");
    let existing = dir.join("results.dsres.tmp");
    fs::write(&existing, b"unrelated file").unwrap();
    fs::write(&output, b"older archive").unwrap();
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| save_result_file(&output, &opts, &report).unwrap());
        }
    });
    assert!(matches!(
        load_archive_file(&output),
        Ok(LoadedFile::Result(_))
    ));
    assert_eq!(fs::read(&existing).unwrap(), b"unrelated file");

    let invalid = dir.join("directory.dsres");
    let sibling = dir.join("directory.dsres.tmp");
    fs::create_dir(&invalid).unwrap();
    fs::write(&sibling, b"preserve").unwrap();
    assert!(save_result_file(&invalid, &opts, &report).is_err());
    assert_eq!(fs::read(&sibling).unwrap(), b"preserve");
    assert!(fs::read_dir(dir).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".dupscan-")));
}

#[test]
fn exact_archive_rejects_mixed_groups_duplicate_members_and_paths_outside_scope() {
    let (dir, opts, mut r) = pairs("integrity");
    let path = dir.join("report.dsres");
    save_result_file(&path, &opts, &r).unwrap();
    let data = fs::read(&path).unwrap();
    let original: Value = serde_json::from_slice(&data).unwrap();
    let bad = dir.join("invalid.dsres");
    let reject = |value: &Value| {
        fs::write(&bad, serde_json::to_vec(value).unwrap()).unwrap();
        assert!(load_archive_file(&bad).is_err());
    };
    for key in ["id", "path", "stamp", "full"] {
        let mut mismatched = original.clone();
        let files = &mut mismatched["report"]["groups"];
        files[0]["files"][1][key] = files[1]["files"][1][key].clone();
        reject(&mismatched);
    }
    let mut duplicate = original.clone();
    duplicate["report"]["groups"][0]["id"] = duplicate["report"]["groups"][1]["id"].clone();
    reject(&duplicate);
    let mut outside = original.clone();
    outside["report"]["groups"][0]["files"][1]["path"] = json!(dir.join("elsewhere.txt"));
    reject(&outside);

    // Even individually valid, distinct file records cannot be moved across exact groups.
    let mut mixed = original;
    let groups = mixed["report"]["groups"].as_array_mut().unwrap();
    let (a, b) = groups.split_at_mut(1);
    std::mem::swap(&mut a[0]["files"][1], &mut b[0]["files"][1]);
    reject(&mixed);
    let (a, b) = r.groups.split_at_mut(1);
    std::mem::swap(&mut a[0].files[1], &mut b[0].files[1]);
    assert!(save_result_file(&path, &opts, &r).is_err());
    assert_eq!(fs::read(&path).unwrap(), data);
    // Also pass a directory as the log path so a failed preflight regression
    // cannot start a real recycle operation.
    let error = recycle(&r, &HashSet::new(), &[r.groups[0].files[1].id], &dir).unwrap_err();
    assert!(error.contains("完整哈希"));
    assert_eq!(fs::read_dir(&opts.roots[0]).unwrap().count(), 4);
}

#[test]
fn post_cleanup_archives_preserve_original_report_totals() {
    let (dir, o, mut report) = pairs("original");
    let path = dir.join("remaining.dsres");
    for left in [1, 0] {
        report.groups.remove(0);
        save_result_file(&path, &o, &report).unwrap();
        let LoadedFile::Result(loaded) = load_archive_file(&path).unwrap() else {
            panic!()
        };
        let (_, r) = loaded.into_parts();
        assert_eq!(r.groups.len(), left);
        assert_eq!(r.progress.groups, 2);
        assert_eq!(r.progress.savings, 8);
    }
}

#[test]
fn cleanup_preflight_rejects_duplicate_group_file_and_identity_records() {
    let (dir, _, r) = pairs("cleanup");
    // An invalid log path is a second guard against actual recycling.
    let reject = |corrupt: &Report| {
        let id = corrupt.groups[0].files[0].id;
        let error = recycle(corrupt, &HashSet::new(), &[id], &dir).unwrap_err();
        assert!(error.contains("重复"), "{error}");
    };
    let mut duplicate = r.clone();
    duplicate.groups[1].id = r.groups[0].id;
    reject(&duplicate);
    let mut duplicate = r.clone();
    duplicate.groups[1].files[0].id = r.groups[0].files[0].id;
    reject(&duplicate);
    let mut duplicate = r.clone();
    duplicate.groups[0].files[1].path = r.groups[0].files[0].path.clone();
    reject(&duplicate);
    let mut duplicate = r.clone();
    duplicate.groups[0].files[1] = r.groups[0].files[0].clone();
    duplicate.groups[0].files[1].path = r.groups[0].files[1].path.clone();
    duplicate.groups[0].files[1].id = r.groups[0].files[1].id;
    reject(&duplicate);
}

fn enumeration(root: &Path, pending: &Path) -> Value {
    let options = Options {
        roots: vec![root.into()],
        disk: Disk::Hdd,
        ..Default::default()
    };
    let progress = Progress {
        paused: true,
        ..Default::default()
    };
    json!({
        "magic":"dupscan-progress","version":1,"savedAt":1,"options":options,
        "disk":"hdd","workers":1,"progress":progress,"stages":[],
        "stageElapsedMs":0,"stageStartHits":0,"stageStartReadBytes":0,
        "warnings":[],"issues":[],
        "phase":{"kind":"enumerate","pending_dirs":[pending.canonicalize().unwrap()],"files":[]}
    })
}

fn from_json(dir: &Path, json: &Value) -> Result<ProgressArchive, String> {
    let path = dir.join("fixture.dsprog");
    fs::write(&path, serde_json::to_vec(json).unwrap()).unwrap();
    match load_archive_file(&path)? {
        LoadedFile::Progress(p) => Ok(p),
        _ => Err("unexpected archive type".into()),
    }
}

fn continue_scan(dir: &Path, saved: ProgressArchive) -> Result<Report, String> {
    let c = Control::from_checkpoint(&saved.progress, &saved.issues);
    c.set_paused(false);
    resume_scan(saved, &dir.join("cache.sqlite"), None, &c)
}

#[test]
fn checkpoints_reject_inconsistent_stage_counts_and_queues() {
    let dir = sandbox("stage");
    let root = dir.join("chosen");
    let pending = root.join("next");
    fs::create_dir_all(&pending).unwrap();
    let snapshot = enumeration(&root, &pending);
    let p = from_json(&dir, &snapshot).unwrap();
    let output = dir.join("checkpoint.dsprog");
    let sibling = dir.join("checkpoint.dsprog.tmp");
    fs::write(&sibling, b"untouched").unwrap();
    save_progress_file(&output, &p).unwrap();
    assert_eq!(fs::read(&sibling).unwrap(), b"untouched");
    for (key, value) in [
        ("stage", json!("fingerprint")),
        ("groups", json!(1)),
        ("paused", json!(false)),
        ("done", json!(1)),
        ("total", json!(1)),
    ] {
        let mut bad = snapshot.clone();
        bad["progress"][key] = value;
        assert!(from_json(&dir, &bad).is_err(), "accepted {key}");
    }
    let mut empty = snapshot.clone();
    empty["phase"]["pending_dirs"] = json!([]);
    empty["progress"]["eligible"] = json!(1);
    empty["progress"]["scanned"] = json!(1);
    assert!(from_json(&dir, &empty).is_err());
    for queue in [
        json!([&pending, &pending]),
        json!([&root, &pending]),
        json!([&dir]),
        json!([root.join("..")]),
    ] {
        let mut bad = snapshot.clone();
        bad["phase"]["pending_dirs"] = queue;
        assert!(from_json(&dir, &bad).is_err());
    }
}

fn full_checkpoint_fixture() -> (PathBuf, Report, Value) {
    let (dir, o, r) = pairs("full-checkpoint");
    let path = dir.join("report.dsres");
    save_result_file(&path, &o, &r).unwrap();
    let report: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let jobs: Vec<_> = report["report"]["groups"]
        .as_array().unwrap().iter()
        .flat_map(|g| g["files"].as_array().unwrap())
        .map(|f| json!({
            "file":f, "done":true, "valid":true,
            "cached":{"identity":f["stamp"]["identity"],"partial":f["full"],"full":f["full"],"media":null}
        }))
        .collect();
    let mut snapshot = enumeration(&o.roots[0], &o.roots[0]);
    snapshot["phase"] = json!({"kind":"full","jobs":jobs});
    snapshot["stages"] = json!(&r.stages[..3]);
    snapshot["progress"] = json!(Progress {
        stage: Stage::Full,
        paused: true,
        done: 4,
        total: 4,
        ..r.progress.clone()
    });
    (dir, r, snapshot)
}

#[test]
fn exact_phase_boundaries_resume_to_the_same_files_as_a_direct_scan() {
    let (dir, direct, snapshot) = full_checkpoint_fixture();
    // Rewind the same four files to each phase boundary. This also covers
    // phases that finish too quickly for a reliable wall-clock pause.
    for (phase, previous) in [("size", 1), ("partial", 2), ("full", 3)] {
        for done in [0, 1, 2, 4] {
            let mut saved = snapshot.clone();
            let mut jobs = saved["phase"]["jobs"].as_array().unwrap().clone();
            for (index, job) in jobs.iter_mut().enumerate() {
                let finished = index < done;
                job["done"] = json!(finished);
                if phase != "full" || !finished {
                    job["file"]["full"] = Value::Null;
                }
                if phase == "size" || (phase == "partial" && !finished) {
                    job["file"]["stamp"]["identity"] = json!("");
                    job["cached"] = json!({"identity":""});
                }
            }
            saved["phase"] = if phase == "size" {
                let files: Vec<_> = jobs.iter().map(|job| &job["file"]).collect();
                json!({"kind":phase, "files":files})
            } else {
                json!({"kind":phase, "jobs":jobs})
            };
            let groups = if phase == "full" { done / 2 } else { 0 };
            saved["stages"] = json!(&direct.stages[..previous]);
            saved["progress"]["stage"] = json!(phase);
            saved["progress"]["done"] = json!(done);
            saved["progress"]["groups"] = json!(groups);
            saved["progress"]["savings"] = json!(groups * 4);
            let archive = from_json(&dir, &saved).unwrap();
            let result = continue_scan(&dir, archive).unwrap();
            assert_eq!(result.progress.errors, 0);
            assert_eq!(result.progress.savings, direct.progress.savings);
            assert_eq!(json!(result.groups), json!(direct.groups), "{phase}/{done}");
        }
    }
}

#[test]
fn completed_hash_checkpoints_require_consistent_job_and_group_counters() {
    let (dir, _, snapshot) = full_checkpoint_fixture();
    from_json(&dir, &snapshot).unwrap();
    for pointer in [
        "/progress/groups",
        "/progress/savings",
        "/progress/done",
        "/phase/jobs/0/cached/full/0",
        "/phase/jobs/0/cached/partial/0",
        "/phase/jobs/0/cached/identity",
        "/phase/jobs/0/done",
        "/stages/0/input",
        "/stages/1/output",
        "/stages/2/output",
    ] {
        let mut bad = snapshot.clone();
        let value = bad.pointer_mut(pointer).unwrap();
        *value = match value {
            Value::Number(n) => json!(n.as_u64().unwrap() ^ 1),
            Value::Bool(v) => json!(!*v),
            Value::String(_) => json!("replaced"),
            _ => panic!(),
        };
        assert!(from_json(&dir, &bad).is_err(), "accepted {pointer}");
    }
}

#[test]
fn resumed_enumeration_reapplies_exclusions_to_each_ancestor() {
    let dir = sandbox("excluded");
    let root = dir.join("selected");
    let excluded = root.join("private");
    let pending = excluded.join("nested");
    fs::create_dir_all(&pending).unwrap();
    for f in ["a.txt", "b.txt"] {
        fs::write(pending.join(f), "duplicates").unwrap()
    }
    let original = enumeration(&root, &pending);
    let report = continue_scan(&dir, from_json(&dir, &original).unwrap()).unwrap();
    assert_eq!(report.groups.len(), 1);
    for rule in [
        "private".to_string(),
        excluded.to_string_lossy().into_owned(),
    ] {
        let mut saved = from_json(&dir, &original).unwrap();
        saved.options.excluded_dirs.push(rule);
        assert!(continue_scan(&dir, saved).is_err());
    }
}

#[cfg(windows)]
#[test]
fn resumed_enumeration_refuses_replaced_junction_inside_selected_tree() {
    let dir = sandbox("junction");
    let chosen = dir.join("chosen");
    let pending = chosen.join("pending");
    let other = dir.join("other");
    fs::create_dir_all(&pending).unwrap();
    fs::create_dir(&other).unwrap();
    for name in ["a.txt", "b.txt"] {
        fs::write(other.join(name), "unrelated").unwrap()
    }
    let snapshot = enumeration(&chosen, &pending);
    let saved = from_json(&dir, &snapshot).unwrap();
    fs::rename(&pending, chosen.join("prior")).unwrap();
    let status=std::process::Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command",
        "New-Item -ItemType Junction -Path $env:DUPSCAN_LINK -Target $env:DUPSCAN_ROOT -ErrorAction Stop | Out-Null"])
        .env("DUPSCAN_LINK",&pending).env("DUPSCAN_ROOT",&other).status().unwrap();
    assert!(status.success());
    let result = continue_scan(&dir, saved);
    fs::remove_dir(&pending).unwrap();
    assert!(result.is_err(), "followed junction on resume");
    assert_eq!(fs::read_dir(&other).unwrap().count(), 2);
}

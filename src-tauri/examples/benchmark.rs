use dupscan::{scan_with_hub, CheckpointHub, Control, Disk, Options, Stage};
use serde_json::json;
use std::{
    fs,
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

fn main() {
    let sandbox = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join(".sandbox_testdata");
    let root = sandbox.join("bench");
    assert!(
        root.is_dir(),
        "Run python .sandbox_testdata/generate.py bench first"
    );
    assert!(root
        .canonicalize()
        .unwrap()
        .starts_with(sandbox.canonicalize().unwrap()));
    let base = sandbox.join("benchmarks").join(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string(),
    );
    fs::create_dir_all(&base).unwrap();
    let options = Options {
        roots: vec![root],
        disk: Disk::Ssd,
        workers: 6,
        ..Default::default()
    };
    let mut records = vec![];
    let mut times = [0.; 2];
    for (i, label) in ["first", "cached"].iter().enumerate() {
        let start = Instant::now();
        let r = scan_with_hub(
            &options,
            &base.join("index.sqlite"),
            None,
            &Control::default(),
            Some(&CheckpointHub::new(options.clone())),
        )
        .unwrap();
        times[i] = start.elapsed().as_secs_f64() * 1000.;
        assert_eq!(r.progress.errors, 0, "{:?}", r.issues);
        assert!(r.warnings.is_empty());
        assert_eq!(r.groups.len(), 600);
        assert_eq!(r.progress.savings, 600 * 524288);
        assert_eq!(
            r.stages.iter().map(|s| s.output).collect::<Vec<_>>(),
            [2800, 2000, 1400, 1200]
        );
        assert_eq!(r.stages[3].stage, Stage::Full);
        if i == 1 {
            assert_eq!(r.progress.read_bytes, 0);
            assert_eq!(r.progress.cache_hits, 3400);
        }
        records
            .push(json!({"name":label,"totalMs":times[i],"stages":r.stages,"summary":r.progress}));
    }
    let record = json!({"workers":6,"runs":records,"speedup":times[0]/times[1]});
    let contents = serde_json::to_string_pretty(&record).unwrap();
    fs::write(base.join("report.json"), &contents).unwrap();
    fs::write(sandbox.join("benchmark.json"), &contents).unwrap();
    println!("{contents}");
}

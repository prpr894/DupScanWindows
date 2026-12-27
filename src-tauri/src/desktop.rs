use crate::*;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::task::spawn_blocking;

struct Results {
    session: String,
    options: Options,
    report: Arc<Report>,
    files: HashMap<u32, (usize, usize)>,
}
struct ActiveScan {
    session: String,
    options: Options,
    control: Arc<Control>,
    hub: Arc<CheckpointHub>,
}
#[derive(Default)]
struct Inner {
    active: Option<ActiveScan>,
    results: Option<Results>,
    cleaning: bool,
    loading: bool,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ActiveSnapshot {
    session: String,
    options: Options,
    progress: Progress,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ResultSnapshot {
    session: String,
    options: Options,
    report: Arc<Report>,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ScanState {
    active: Option<ActiveSnapshot>,
    results: Option<ResultSnapshot>,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Finished {
    session: String,
    error: Option<String>,
}
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum LoadedArchiveResponse {
    Result {
        session: String,
        options: Options,
        report: Arc<Report>,
    },
    Progress {
        session: String,
        options: Options,
        progress: Progress,
    },
}

fn build_file_map(report: &Report) -> HashMap<u32, (usize, usize)> {
    let mut files = HashMap::with_capacity(report.groups.iter().map(|g| g.files.len()).sum());
    for (i, g) in report.groups.iter().enumerate() {
        for (j, f) in g.files.iter().enumerate() {
            files.insert(f.id, (i, j));
        }
    }
    files
}

async fn drive_scan_task(
    app: AppHandle,
    session: String,
    client_options: Options,
    control: Arc<Control>,
    mut task: tokio::task::JoinHandle<Result<Report, String>>,
) -> Result<Arc<Report>, String> {
    // A finished task wakes the driver immediately, even between progress ticks.
    let response = loop {
        let _ = app.emit(
            "scan-progress",
            Tick {
                session: session.clone(),
                progress: control.snapshot(),
            },
        );
        if let Ok(response) = tokio::time::timeout(Duration::from_millis(100), &mut task).await {
            break response;
        }
    };
    let outcome = response
        .map_err(|e| format!("扫描线程中止 · {e}"))
        .and_then(|r| r)
        .map(Arc::new);
    let results = outcome.as_ref().ok().map(|report| Results {
        session: session.clone(),
        options: client_options,
        report: report.clone(),
        files: build_file_map(report),
    });
    {
        let state = app.state::<AppData>();
        let mut inner = state.inner.lock().unwrap();
        inner.active = None;
        inner.results = results;
    }
    // Only the initiating command returns the report. A reattached view or a
    // resumed job uses this small notification to fetch the retained snapshot.
    let _ = app.emit(
        "scan-finished",
        Finished {
            session,
            error: outcome.as_ref().err().cloned(),
        },
    );
    outcome
}

impl Results {
    fn remove_successes(&mut self, removed: &HashSet<u32>) {
        if removed.is_empty() {
            return;
        }
        // Keep original progress and stage statistics even when the last group
        // disappears. Dropping stale IDs also prevents actions on hidden members.
        let report = Arc::make_mut(&mut self.report);
        let similar = report.mode == Mode::Similar;
        report.groups.retain_mut(|g| {
            if similar && removed.contains(&g.files[0].id) {
                return false;
            }
            let before = g.files.len();
            g.files.retain(|file| !removed.contains(&file.id));
            if g.files.len() < 2 {
                return false;
            }
            if g.files.len() != before {
                g.savings = g.files.iter().map(|f| f.size).sum::<u64>()
                    - g.files.iter().map(|f| f.size).max().unwrap_or(0);
                g.score = g.files.iter().map(|f| f.similarity).fold(100., f64::min);
                g.kind = g.files[0].kind;
            }
            true
        });
        self.files = build_file_map(report);
    }
}

// Only one load may publish a new session. Keep the old session intact on
// read/validation failure, and forbid cleanup during the asynchronous read.
struct Loading<'a>(&'a Mutex<Inner>);
impl<'a> Loading<'a> {
    fn begin(state: &'a Mutex<Inner>) -> Result<Self, String> {
        let mut inner = state.lock().unwrap();
        if inner.loading || inner.active.is_some() || inner.cleaning {
            return Err("请等待当前任务结束后再加载存档".into());
        }
        inner.loading = true;
        Ok(Self(state))
    }
}
impl Drop for Loading<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().loading = false;
    }
}

struct AppData {
    inner: Mutex<Inner>,
    directory: PathBuf,
    sandbox: Option<PathBuf>,
    ffmpeg: OnceLock<Option<PathBuf>>,
}
impl AppData {
    fn ffmpeg(&self) -> Option<PathBuf> {
        self.ffmpeg.get_or_init(detect_ffmpeg).clone()
    }
    fn file(&self, session: &str, id: u32) -> Result<FileItem, String> {
        let inner = self.inner.lock().unwrap();
        let results = inner
            .results
            .as_ref()
            .filter(|r| r.session == session)
            .ok_or("扫描结果已过期")?;
        let &(g, f) = results.files.get(&id).ok_or("无效的文件编号")?;
        Ok(results.report.groups[g].files[f].clone())
    }
    fn archive_path(&self, path: String) -> Result<PathBuf, String> {
        if let Some(root) = &self.sandbox {
            archive::validate_sandbox_paths(root, std::iter::once(path.as_str()))?;
        }
        platform::archive_path(&path)
    }
    fn log(&self) -> PathBuf {
        self.directory.join("operations.jsonl")
    }
}

#[derive(Serialize, Clone)]
struct Tick {
    session: String,
    progress: Progress,
}

#[tauri::command]
async fn ffmpeg_available(app: AppHandle) -> Result<bool, String> {
    spawn_blocking(move || app.state::<AppData>().ffmpeg().is_some())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn scan_state(app: AppHandle) -> ScanState {
    // Reattaching can serialize a full report. Keep it off the window thread.
    let state = app.state::<AppData>();
    let inner = state.inner.lock().unwrap();
    let active = inner.active.as_ref().map(|a| ActiveSnapshot {
        session: a.session.clone(),
        options: a.options.clone(),
        progress: a.control.snapshot(),
    });
    let results = if active.is_some() {
        None
    } else {
        inner.results.as_ref().map(|r| ResultSnapshot {
            session: r.session.clone(),
            options: r.options.clone(),
            report: r.report.clone(),
        })
    };
    ScanState { active, results }
}

#[tauri::command]
async fn start_scan(
    app: AppHandle,
    session: String,
    mut options: Options,
) -> Result<Arc<Report>, String> {
    options.validate()?;
    let state = app.state::<AppData>();
    if let Some(root) = &state.sandbox {
        for p in &options.roots {
            if !p.canonicalize().is_ok_and(|path| path.starts_with(root)) {
                return Err("沙盒模式仅能扫描测试数据".into());
            }
        }
    }
    let client_options = options.clone();
    options
        .excluded_dirs
        .push(platform::display_path(&state.directory));
    let control = Arc::new(Control::default());
    let hub = Arc::new(CheckpointHub::new(client_options.clone()));
    {
        let mut inner = state.inner.lock().unwrap();
        if inner.loading || inner.active.is_some() || inner.cleaning {
            return Err("已有任务正在进行".into());
        }
        inner.results = None;
        inner.active = Some(ActiveScan {
            session: session.clone(),
            options: client_options.clone(),
            control: control.clone(),
            hub: hub.clone(),
        });
    }
    let worker = app.clone();
    let gate = control.clone();
    let hub_worker = hub.clone();
    let task = spawn_blocking(move || {
        let state = worker.state::<AppData>();
        let video = if options.mode == Mode::Similar && options.kinds.contains(&Kind::Video) {
            state.ffmpeg()
        } else {
            None
        };
        scan_with_hub(
            &options,
            &state.directory.join("index.sqlite"),
            video.as_deref(),
            &gate,
            Some(&hub_worker),
        )
    });
    drive_scan_task(app, session, client_options, control, task).await
}

#[tauri::command]
async fn save_result(
    state: State<'_, AppData>,
    session: String,
    path: String,
) -> Result<(), String> {
    let (options, report) = {
        let inner = state.inner.lock().unwrap();
        if inner.loading || inner.cleaning {
            return Err("请等待当前任务完成".into());
        }
        let r = inner
            .results
            .as_ref()
            .filter(|r| r.session == session)
            .ok_or("当前没有可保存的扫描结果")?;
        (r.options.clone(), r.report.clone())
    };
    let target = state.archive_path(path)?;
    spawn_blocking(move || save_result_file(&target, &options, &report))
        .await
        .map_err(|e| format!("保存线程中止 · {e}"))?
}

#[tauri::command]
async fn save_progress(
    state: State<'_, AppData>,
    session: String,
    path: String,
) -> Result<(), String> {
    let (control, hub) = {
        let inner = state.inner.lock().unwrap();
        let active = inner
            .active
            .as_ref()
            .filter(|a| a.session == session)
            .ok_or("当前没有可保存的扫描任务")?;
        (active.control.clone(), active.hub.clone())
    };
    let target = state.archive_path(path)?;
    spawn_blocking(move || {
        let archive = hub.capture(&control)?;
        save_progress_file(&target, &archive)
    })
    .await
    .map_err(|e| format!("保存线程中止 · {e}"))?
}

#[tauri::command]
async fn load_archive(
    app: AppHandle,
    session: String,
    path: String,
) -> Result<LoadedArchiveResponse, String> {
    let state = app.state::<AppData>();
    let _loading = Loading::begin(&state.inner)?;
    let source = state.archive_path(path)?;
    let sandbox = state.sandbox.clone();
    let loaded = spawn_blocking(move || {
        let loaded = load_archive_file(&source)?;
        if let Some(root) = sandbox {
            match &loaded {
                LoadedFile::Result(r) => {
                    archive::validate_sandbox_paths(&root, r.referenced_paths())?
                }
                LoadedFile::Progress(p) => {
                    archive::validate_sandbox_paths(&root, p.referenced_paths().into_iter())?
                }
            }
        }
        Ok::<_, String>(loaded)
    })
    .await
    .map_err(|e| format!("读取线程中止 · {e}"))??;
    match loaded {
        LoadedFile::Result(archive) => {
            let (options, report) = archive.into_parts();
            let report = Arc::new(report);
            let files = build_file_map(&report);
            let mut inner = state.inner.lock().unwrap();
            if inner.active.is_some() || inner.cleaning {
                return Err("请等待当前任务结束后再加载存档".into());
            }
            inner.results = Some(Results {
                session: session.clone(),
                options: options.clone(),
                report: report.clone(),
                files,
            });
            Ok(LoadedArchiveResponse::Result {
                session,
                options,
                report,
            })
        }
        LoadedFile::Progress(mut archive) => {
            let client_options = archive.options.clone();
            let control = Arc::new(Control::from_checkpoint(&archive.progress, &archive.issues));
            let initial_progress = control.snapshot();
            let hub = Arc::new(CheckpointHub::from_archive(&archive));
            // Apply the current machine's private directory on every resumption.
            // Keep this runtime-only rule out of the displayed and persisted settings.
            archive
                .options
                .excluded_dirs
                .push(platform::display_path(&state.directory));
            {
                let mut inner = state.inner.lock().unwrap();
                if inner.active.is_some() || inner.cleaning {
                    return Err("请等待当前任务结束后再加载存档".into());
                }
                inner.results = None;
                inner.active = Some(ActiveScan {
                    session: session.clone(),
                    options: client_options.clone(),
                    control: control.clone(),
                    hub: hub.clone(),
                });
            }
            let worker = app.clone();
            let gate = control.clone();
            let hub_worker = hub.clone();
            let task = spawn_blocking(move || {
                let state = worker.state::<AppData>();
                let video = if archive.options.mode == Mode::Similar
                    && archive.options.kinds.contains(&Kind::Video)
                {
                    state.ffmpeg()
                } else {
                    None
                };
                resume_scan_with_hub(
                    archive,
                    &state.directory.join("index.sqlite"),
                    video.as_deref(),
                    &gate,
                    Some(&hub_worker),
                )
            });
            let driver_app = app.clone();
            let driver_session = session.clone();
            let driver_options = client_options.clone();
            let driver_control = control.clone();
            tokio::spawn(async move {
                let _ = drive_scan_task(
                    driver_app,
                    driver_session,
                    driver_options,
                    driver_control,
                    task,
                )
                .await;
            });
            Ok(LoadedArchiveResponse::Progress {
                session,
                options: client_options,
                progress: initial_progress,
            })
        }
    }
}

#[tauri::command]
fn scan_control(
    state: State<'_, AppData>,
    session: String,
    action: String,
) -> Result<Option<CancelPrompt>, String> {
    let inner = state.inner.lock().unwrap();
    let active = inner
        .active
        .as_ref()
        .filter(|a| a.session == session)
        .ok_or("任务已结束")?;
    let ctl = &active.control;
    match action.as_str() {
        "pause" => ctl.set_paused(true),
        "resume" => ctl.set_paused(false),
        "requestCancel" => return ctl.request_cancel(),
        "cancelKeep" => ctl.cancel_and_keep(),
        "cancel" => ctl.cancel(),
        _ => return Err("无效操作".to_string()),
    }
    Ok(None)
}
#[tauri::command]
async fn file_preview(
    state: State<'_, AppData>,
    session: String,
    id: u32,
) -> Result<Preview, String> {
    let file = state.file(&session, id)?;
    spawn_blocking(move || preview(&file))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn reveal_file(state: State<'_, AppData>, session: String, id: u32) -> Result<(), String> {
    let item = state.file(&session, id)?;
    spawn_blocking(move || {
        platform::checked_open(&item, false)?;
        let explorer = PathBuf::from(std::env::var_os("SystemRoot").ok_or("无法定位资源管理器")?)
            .join("explorer.exe");
        std::process::Command::new(explorer)
            .arg("/select,")
            .arg(item.path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn recycle_selected(
    state: State<'_, AppData>,
    session: String,
    ids: Vec<u32>,
) -> Result<CleanupResult, String> {
    let report = {
        let mut inner = state.inner.lock().unwrap();
        if inner.loading || inner.cleaning || inner.active.is_some() {
            return Err("请等待当前任务完成".into());
        }
        let r = inner
            .results
            .as_ref()
            .filter(|r| r.session == session)
            .ok_or("扫描结果已过期")?;
        let data = r.report.clone();
        inner.cleaning = true;
        data
    };
    let log = state.log();
    let response = spawn_blocking(move || recycle(&report, &HashSet::new(), &ids, &log)).await;
    let mut inner = state.inner.lock().unwrap();
    inner.cleaning = false;
    let result = response.map_err(|e| format!("清理线程中止 · {e}"))??;
    if let Some(r) = inner.results.as_mut() {
        let removed = result
            .entries
            .iter()
            .filter(|e| e.success)
            .map(|e| e.id)
            .collect();
        r.remove_successes(&removed);
    }
    Ok(result)
}
#[tauri::command]
async fn operation_history(state: State<'_, AppData>) -> Result<Vec<LogEntry>, String> {
    let log = state.log();
    spawn_blocking(move || history(&log))
        .await
        .map_err(|e| e.to_string())?
}

pub fn run() {
    let mut context = tauri::generate_context!();
    let sandbox = std::env::var_os("DUPSCAN_SANDBOX").map(|dir| {
        let path = PathBuf::from(dir).canonicalize().expect("测试目录不存在");
        assert!(
            path.ends_with(".sandbox_testdata") && path.join("generate.py").is_file(),
            "沙盒位置无效"
        );
        let data = PathBuf::from(platform::display_path(&path)).join("desktop-data");
        context.config_mut().app.app_directories_override =
            Some(tauri::utils::config::AppDirectoriesOverride::Root(data));
        path
    });
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let directory = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&directory)?;
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_title(&format!(
                    "DupScan  ·  文件查重 v{}",
                    env!("CARGO_PKG_VERSION")
                ));
            }
            app.manage(AppData {
                inner: Mutex::default(),
                directory,
                sandbox,
                ffmpeg: OnceLock::new(),
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppData>();
                let inner = state.inner.lock().unwrap();
                if inner.cleaning {
                    api.prevent_close();
                }
                if let Some(a) = &inner.active {
                    a.control.cancel();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            ffmpeg_available,
            scan_state,
            start_scan,
            scan_control,
            save_result,
            save_progress,
            load_archive,
            file_preview,
            reveal_file,
            recycle_selected,
            operation_history
        ])
        .run(context)
        .expect("DupScan 启动失败");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(mode: Mode) -> Results {
        let file = |id| FileItem {
            id,
            path: format!("sample-{id}"),
            size: 10,
            modified: 0,
            kind: Kind::Text,
            width: 0,
            height: 0,
            similarity: 100.,
            stamp: Default::default(),
            full: Some([0; 32]),
        };
        let groups = vec![Group::new(0, vec![file(1), file(2), file(3)], 100.)];
        let report = Arc::new(Report {
            mode,
            disk: Disk::Hdd,
            workers: 1,
            partial: true,
            progress: Progress {
                groups: 1,
                savings: 20,
                stage: Stage::Full,
                done: 3,
                total: 6,
                ..Default::default()
            },
            groups,
            stages: vec![],
            warnings: vec![],
            issues: vec![],
        });
        Results {
            session: "test".into(),
            options: Options::default(),
            files: build_file_map(&report),
            report,
        }
    }

    #[test]
    fn cleanup_retains_scan_statistics_and_invalidates_hidden_ids() {
        let mut results = sample(Mode::Exact);
        let saved = results.report.clone();
        results.remove_successes(&HashSet::from([1]));
        assert_eq!(saved.groups[0].files.len(), 3);
        assert_eq!(results.report.groups[0].savings, 10);
        assert_eq!(results.files.get(&2), Some(&(0, 0)));
        assert!(!results.files.contains_key(&1));
        results.remove_successes(&HashSet::from([2]));
        assert!(results.files.is_empty());
        assert!(results.report.groups.is_empty());
        assert_eq!(results.report.progress.groups, 1);
        assert_eq!(results.report.progress.savings, 20);
        assert!(results.report.partial);
        let mut similar = sample(Mode::Similar);
        similar.remove_successes(&HashSet::from([1]));
        assert!(similar.files.is_empty());
        assert!(similar.report.groups.is_empty());
    }

    #[test]
    fn loading_is_exclusive_and_failure_keeps_previous_session() {
        let state = Mutex::new(Inner {
            results: Some(sample(Mode::Exact)),
            ..Default::default()
        });
        let guard = Loading::begin(&state).unwrap();
        assert!(Loading::begin(&state).is_err());
        drop(guard);
        let inner = state.lock().unwrap();
        assert!(!inner.loading);
        assert_eq!(inner.results.as_ref().unwrap().session, "test");
    }

    #[test]
    fn finish_event_never_duplicates_result_payload() {
        let payload = serde_json::to_value(Finished {
            session: "session".into(),
            error: None,
        })
        .unwrap();
        assert_eq!(
            payload,
            serde_json::json!({"session":"session","error":null})
        );
    }
}

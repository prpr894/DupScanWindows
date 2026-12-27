mod archive;
pub use archive::{
    load_archive_file, save_progress_file, save_result_file, LoadedFile, ProgressArchive,
    ResultArchive,
};
mod cleanup;
pub use cleanup::{history, recycle, CleanupResult, LogEntry};
mod cache;
mod edit;
mod engine;
mod enumerate;
mod hash;
mod media;
mod model;
mod platform;
mod similar;
mod video;
pub use engine::{resume_scan, resume_scan_with_hub, scan, scan_with_hub, CheckpointHub};
pub use media::{preview, Preview};
pub use model::*;
pub use video::detect_ffmpeg;
#[cfg(feature = "desktop")]
mod desktop;
#[cfg(feature = "desktop")]
pub use desktop::run;

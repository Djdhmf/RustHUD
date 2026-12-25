use crate::config;
use tracing_appender::{non_blocking::WorkerGuard, rolling};

/// Starts daily rolling file logging. Keep the guard alive so buffered lines are flushed.
pub fn init() -> Option<WorkerGuard> {
    let dir = config::data_dir().join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    let appender = rolling::Builder::new()
        .rotation(rolling::Rotation::DAILY)
        .filename_prefix("rusthud")
        .filename_suffix("log")
        .max_log_files(5)
        .build(dir)
        .ok()?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt().with_writer(writer).with_ansi(false).init();
    Some(guard)
}

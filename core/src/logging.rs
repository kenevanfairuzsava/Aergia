//! Structured logging setup, centralized in one `init_logging()` call.
//!
//! Logs go to the console and to a local, daily-rotating file under the
//! OS's per-user app-data folder. Nothing here ever transmits a log
//! anywhere; callers must not log raw credentials or page contents.

use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{
    EnvFilter, fmt, fmt::format::FmtSpan, layer::SubscriberExt, util::SubscriberInitExt,
};

#[derive(Debug)]
pub enum LoggingError {
    /// The OS did not report a usable per-user app-data directory.
    NoAppDataDir,
    Io(std::io::Error),
}

impl std::fmt::Display for LoggingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoggingError::NoAppDataDir => write!(f, "could not determine a local app-data directory"),
            LoggingError::Io(e) => write!(f, "I/O error setting up logging: {e}"),
        }
    }
}

impl std::error::Error for LoggingError {}

impl From<std::io::Error> for LoggingError {
    fn from(e: std::io::Error) -> Self {
        LoggingError::Io(e)
    }
}

/// `%LOCALAPPDATA%/Aergia/logs` on Windows (platform-equivalent elsewhere).
pub fn log_directory() -> Result<PathBuf, LoggingError> {
    let dirs = ProjectDirs::from("com", "", "Aergia").ok_or(LoggingError::NoAppDataDir)?;
    Ok(dirs.data_local_dir().join("logs"))
}

/// Configures console + rotating-file logging in one call. The returned
/// [`WorkerGuard`] must be kept alive for as long as the app runs (dropping
/// it flushes and stops the background file writer).
///
/// Log level is read from the `AERGIA_LOG` environment variable (e.g.
/// `AERGIA_LOG=debug`), defaulting to `info` when unset or invalid.
pub fn init_logging() -> Result<WorkerGuard, LoggingError> {
    init_logging_in(&log_directory()?)
}

/// Same as [`init_logging`], but writes the log file under `dir` instead of
/// the OS app-data directory. Exposed so tests don't write into the real
/// per-user app-data folder.
pub fn init_logging_in(dir: &Path) -> Result<WorkerGuard, LoggingError> {
    std::fs::create_dir_all(dir)?;

    let file_appender = tracing_appender::rolling::daily(dir, "aergia.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let env_filter = EnvFilter::try_from_env("AERGIA_LOG").unwrap_or_else(|_| EnvFilter::new("info"));

    // CLOSE span events mean every #[tracing::instrument]-ed function (e.g.
    // every Tauri command) logs at least one line per invocation, even if it
    // never emits an event itself.
    let console_layer = fmt::layer()
        .with_target(false)
        .with_span_events(FmtSpan::CLOSE);
    let file_layer = fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false)
        .with_span_events(FmtSpan::CLOSE);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(console_layer)
        .with(file_layer)
        .try_init()
        .ok(); // a subscriber is already set (e.g. a second init_logging in tests); keep the first.

    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_directory_is_under_the_aergia_app_data_folder() {
        let dir = log_directory().expect("should resolve a log directory");
        assert!(dir.to_string_lossy().contains("Aergia"));
        assert!(dir.ends_with("logs"));
    }

    #[test]
    fn init_logging_in_creates_a_log_file_after_a_log_line() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = init_logging_in(dir.path()).expect("should init logging");
        tracing::info!("test log line from init_logging_in_creates_a_log_file_after_a_log_line");
        drop(_guard); // flush the non-blocking writer

        let has_log_file = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().starts_with("aergia.log"));
        assert!(has_log_file, "expected a rotating log file to be created");
    }
}

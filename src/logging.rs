use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_subscriber::{
    fmt::MakeWriter, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter,
};

use crate::config::{log_dir, AppConfig};

static LOGGING_ENABLED: OnceLock<Arc<AtomicBool>> = OnceLock::new();

pub fn init(config: &AppConfig) -> Option<WorkerGuard> {
    let enabled = LOGGING_ENABLED
        .get_or_init(|| Arc::new(AtomicBool::new(config.logging_enabled)))
        .clone();
    enabled.store(config.logging_enabled, Ordering::Relaxed);

    if let Err(error) = cleanup_old_logs(config.log_retention_days) {
        eprintln!("FleetPeek: failed to clean old logs: {error:#}");
    }

    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| "fleetpeek=info,warn".into());
    let stdout_layer = tracing_subscriber::fmt::layer().with_writer(io::stderr);

    let Ok(file_appender) = create_file_appender() else {
        tracing_subscriber::registry()
            .with(env_filter)
            .with(stdout_layer)
            .init();
        return None;
    };

    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);
    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(ToggleLogWriter {
            enabled,
            writer: file_writer,
        });

    tracing_subscriber::registry()
        .with(env_filter)
        .with(stdout_layer)
        .with(file_layer)
        .init();

    Some(guard)
}

pub fn set_enabled(enabled: bool) {
    if let Some(flag) = LOGGING_ENABLED.get() {
        flag.store(enabled, Ordering::Relaxed);
    }
}

pub fn cleanup_old_logs(retention_days: u64) -> Result<()> {
    let dir = log_dir();
    if !dir.exists() {
        return Ok(());
    }

    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(
            retention_days.saturating_mul(24 * 60 * 60),
        ))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    for entry in fs::read_dir(&dir).with_context(|| format!("failed to read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if !is_log_file(&path) {
            continue;
        }

        let metadata = entry.metadata()?;
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if modified < cutoff {
            fs::remove_file(&path)
                .with_context(|| format!("failed to remove old log {}", path.display()))?;
        }
    }

    Ok(())
}

fn create_file_appender() -> Result<tracing_appender::rolling::RollingFileAppender> {
    let dir = log_dir();
    fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
    Ok(tracing_appender::rolling::daily(dir, "fleetpeek.log"))
}

fn is_log_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.starts_with("fleetpeek.log"))
        .unwrap_or(false)
}

#[derive(Clone)]
struct ToggleLogWriter {
    enabled: Arc<AtomicBool>,
    writer: NonBlocking,
}

impl<'a> MakeWriter<'a> for ToggleLogWriter {
    type Writer = ToggleWriter;

    fn make_writer(&'a self) -> Self::Writer {
        ToggleWriter {
            enabled: self.enabled.load(Ordering::Relaxed),
            writer: self.writer.clone(),
        }
    }
}

struct ToggleWriter {
    enabled: bool,
    writer: NonBlocking,
}

impl Write for ToggleWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.enabled {
            self.writer.write(buf)
        } else {
            Ok(buf.len())
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.enabled {
            self.writer.flush()
        } else {
            Ok(())
        }
    }
}

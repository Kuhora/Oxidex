use std::sync::atomic::{AtomicBool, Ordering};

use log::{Log, Metadata, Record};

use super::ExecutionError;

static INSTALLED: AtomicBool = AtomicBool::new(false);

/// The host explicitly installs this as its process-wide log facade before
/// execution. Pass None to discard all records, or delegate non-driver logs.
pub struct DriverLogFilter(pub Option<&'static dyn Log>);

impl DriverLogFilter {
    pub fn install(&'static self) -> Result<(), ExecutionError> {
        log::set_logger(self).map_err(|_| ExecutionError::LoggingPolicy)?;
        INSTALLED.store(true, Ordering::Release);
        Ok(())
    }
}

pub(super) fn allowed(target: &str) -> bool {
    !["tokio_postgres", "mysql_async", "mysql_common"]
        .iter()
        .any(|driver| {
            target == *driver
                || target
                    .strip_prefix(driver)
                    .is_some_and(|part| part.starts_with("::"))
        })
}

impl Log for DriverLogFilter {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        allowed(metadata.target()) && self.0.is_some_and(|log| log.enabled(metadata))
    }

    fn log(&self, record: &Record<'_>) {
        // log macros can bypass enabled(). Reject before formatting arguments.
        if allowed(record.target())
            && let Some(log) = self.0
        {
            log.log(record);
        }
    }

    fn flush(&self) {
        if let Some(log) = self.0 {
            log.flush();
        }
    }
}

pub(crate) fn require_filter() -> Result<(), ExecutionError> {
    INSTALLED
        .load(Ordering::Acquire)
        .then_some(())
        .ok_or(ExecutionError::LoggingPolicy)
}

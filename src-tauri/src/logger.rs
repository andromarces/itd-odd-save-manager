// ITD ODD Save Manager by andromarces

use log::{Log, Metadata, Record};
use std::error::Error;
use std::panic::{AssertUnwindSafe, catch_unwind};
use tauri::AppHandle;

/// Registers the log plugin and attaches its logger inside a `PanicGuard`.
///
/// A release build logs to the file only. A failed write makes `fern` write to stderr, and panic
/// when that write fails too, as it does for a pipe that the launcher closed.
pub(crate) fn register(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    let builder = tauri_plugin_log::Builder::new()
        .level(log::LevelFilter::Info)
        .max_file_size(1_000_000)
        .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepOne);
    #[cfg(not(debug_assertions))]
    let builder = builder
        .clear_targets()
        .target(tauri_plugin_log::Target::new(
            tauri_plugin_log::TargetKind::LogDir { file_name: None },
        ));
    let (plugin, max_level, logger) = builder.split(app)?;
    tauri_plugin_log::attach_logger(max_level, Box::new(PanicGuard(logger)))?;
    app.plugin(plugin)?;
    Ok(())
}

/// Keeps a panic of the wrapped logger away from the caller.
struct PanicGuard(Box<dyn Log>);

impl Log for PanicGuard {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.0.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        // The panic hook has already reported the panic where stderr works.
        let _ = catch_unwind(AssertUnwindSafe(|| self.0.log(record)));
    }

    fn flush(&self) {
        self.0.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PanickingLogger;

    impl Log for PanickingLogger {
        fn enabled(&self, _: &Metadata) -> bool {
            true
        }

        fn log(&self, _: &Record) {
            panic!("log write failure");
        }

        fn flush(&self) {}
    }

    /// Requirement: a failure to write a log record does not unwind into the caller.
    /// Not redundant: no other test uses a logger that fails.
    #[test]
    fn panic_of_the_logger_stays_inside_the_guard() {
        PanicGuard(Box::new(PanickingLogger)).log(&Record::builder().build());
    }
}

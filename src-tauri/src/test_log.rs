// ITD ODD Save Manager by andromarces

use log::{Level, LevelFilter, Log, Metadata, Record};
use std::cell::RefCell;
use std::sync::Once;

thread_local! {
    static ENTRIES: RefCell<Vec<(Level, String)>> = const { RefCell::new(Vec::new()) };
}

struct ThreadCapture;

impl Log for ThreadCapture {
    fn enabled(&self, _: &Metadata) -> bool {
        true
    }

    fn log(&self, record: &Record) {
        ENTRIES.with(|entries| {
            entries
                .borrow_mut()
                .push((record.level(), record.args().to_string()));
        });
    }

    fn flush(&self) {}
}

/// Runs `f` and returns the entries that the current thread logged at `info` or above, the level
/// of the release log. Entries of other threads are not included, so parallel tests are safe.
pub(crate) fn capture<T>(f: impl FnOnce() -> T) -> (T, Vec<(Level, String)>) {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&ThreadCapture).expect("no other test logger");
        log::set_max_level(LevelFilter::Info);
    });
    ENTRIES.with(|entries| entries.borrow_mut().clear());
    let result = f();
    (result, ENTRIES.with(|entries| entries.take()))
}

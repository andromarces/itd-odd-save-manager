// ITD ODD Save Manager by andromarces

//! Holds the log messages of work that runs before the logger exists, so they can be logged later.
//!
//! Code on such a path logs with `startup_log!`. Outside `capture` the macro logs at once.

use log::Level;
use std::cell::RefCell;
use std::fmt::Arguments;

/// A message that waits for the logger.
pub(crate) struct Message {
    level: Level,
    target: &'static str,
    text: String,
}

thread_local! {
    static PENDING: RefCell<Option<Vec<Message>>> = const { RefCell::new(None) };
}

/// Logs like `log::log!`, but holds the message while the current thread runs `capture`.
macro_rules! startup_log {
    ($level:ident, $($arg:tt)+) => {
        $crate::startup_log::record(log::Level::$level, module_path!(), format_args!($($arg)+))
    };
}
pub(crate) use startup_log;

pub(crate) fn record(level: Level, target: &'static str, args: Arguments) {
    PENDING.with(|pending| match pending.borrow_mut().as_mut() {
        Some(messages) => messages.push(Message {
            level,
            target,
            text: args.to_string(),
        }),
        None => log::log!(target: target, level, "{}", args),
    });
}

/// Runs `f` and returns the `startup_log!` messages of the current thread instead of logging them.
/// Calls must not nest.
pub(crate) fn capture<T>(f: impl FnOnce() -> T) -> (T, Vec<Message>) {
    PENDING.with(|pending| *pending.borrow_mut() = Some(Vec::new()));
    let result = f();
    let messages = PENDING.with(|pending| pending.borrow_mut().take());
    (result, messages.unwrap_or_default())
}

/// Logs the held messages in their original order.
pub(crate) fn replay(messages: Vec<Message>) {
    for Message {
        level,
        target,
        text,
    } in messages
    {
        log::log!(target: target, level, "{}", text);
    }
}

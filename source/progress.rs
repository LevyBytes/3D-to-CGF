//! A line saying what a long read is doing now, for the window to show while it waits.
//!
//! The library sets it at each step of reading a `.blend` collection; the window asks for it
//! while a side is loading. It is one line for the whole program: the last step set wins.

use std::sync::Mutex;

static LINE: Mutex<String> = Mutex::new(String::new());

/// Say what is being done now.
pub fn set(text: impl Into<String>) {
    if let Ok(mut line) = LINE.lock() {
        *line = text.into();
    }
}

/// What is being done now, or an empty line when nothing long is running.
pub fn get() -> String {
    LINE.lock().map(|line| line.clone()).unwrap_or_default()
}

/// Nothing long is running any more.
pub fn clear() {
    set(String::new());
}

/// Held by the tests that set the line, which is one for the whole program, so they do not
/// run over each other.
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_then_clear() {
        let _alone = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set("Working out material 1 of 2");
        assert_eq!(get(), "Working out material 1 of 2");
        clear();
        assert_eq!(get(), "");
    }
}

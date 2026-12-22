//! The interface language: English or Simplified Chinese, chosen once at launch.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

static CHINESE: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The language asked for with `speaking`, for what runs there and nothing else.
    static ASKED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Set first thing at launch (from the user's setting or the system language), before any text is made.
pub fn set_chinese(chinese: bool) {
    CHINESE.store(chinese, Ordering::Relaxed);
}

pub fn is_chinese() -> bool {
    ASKED.get().unwrap_or_else(|| CHINESE.load(Ordering::Relaxed))
}

/// What `make` makes with its texts in this language, whichever one the interface shows.
pub fn speaking<T>(chinese: bool, make: impl FnOnce() -> T) -> T {
    struct Before(Option<bool>);
    impl Drop for Before {
        fn drop(&mut self) {
            ASKED.set(self.0);
        }
    }
    let _before = Before(ASKED.replace(Some(chinese)));
    make()
}

/// The English or the Chinese text, whichever the interface shows.
pub fn l(en: &str, zh: &str) -> String {
    if is_chinese() { zh.to_string() } else { en.to_string() }
}

/// `l` with `format!` arguments captured from the call site: `lf!("{n} files", "{n} 个文件")`.
#[macro_export]
macro_rules! lf {
    ($en:literal, $zh:literal) => {
        if $crate::lang::is_chinese() { format!($zh) } else { format!($en) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_asked_for_is_for_what_runs_there_only() {
        let before = is_chinese();
        let text = || l("Push", "推送");
        assert_eq!(speaking(true, text), "推送");
        assert_eq!(speaking(false, text), "Push");
        speaking(!before, || {
            assert_eq!(speaking(before, is_chinese), before);
            assert_eq!(is_chinese(), !before, "back to the one around it");
            assert_eq!(std::thread::spawn(is_chinese).join().unwrap(), before, "another thread keeps the interface's");
        });
        let failed = std::panic::catch_unwind(|| speaking(!before, || std::panic::resume_unwind(Box::new(()))));
        assert!(failed.is_err());
        assert_eq!(is_chinese(), before);
    }
}

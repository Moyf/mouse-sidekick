//! Minimal two-language support: every user-visible string is written as
//! `lang::s("English", "中文")`. The runtime language is a process-wide atomic
//! so tray menus, the toolbar and message boxes can switch without restart.

use std::sync::atomic::{AtomicUsize, Ordering};

pub const EN: usize = 0;
pub const ZH: usize = 1;
pub static LANGUAGE: AtomicUsize = AtomicUsize::new(EN);

pub fn set(language: usize) {
    LANGUAGE.store(language.min(ZH), Ordering::Relaxed);
}

pub fn current() -> usize {
    LANGUAGE.load(Ordering::Relaxed)
}

pub fn from_tag(tag: &str) -> usize {
    if tag.trim().eq_ignore_ascii_case("zh") {
        ZH
    } else {
        EN
    }
}

pub fn tag(language: usize) -> &'static str {
    if language == ZH {
        "zh"
    } else {
        "en"
    }
}

/// First-run default from the OS UI language (Chinese primary → zh).
pub fn detect() -> usize {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    // Primary language ID 0x04 is Chinese, across all Chinese locales.
    if unsafe { GetUserDefaultUILanguage() } & 0x3FF == 0x04 {
        ZH
    } else {
        EN
    }
}

/// Pick the string for the current language. Accepts both static and
/// formatted text.
pub fn s(en: impl AsRef<str>, zh: impl AsRef<str>) -> String {
    if current() == ZH {
        zh.as_ref().into()
    } else {
        en.as_ref().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tags_roundtrip_and_detect_falls_back_to_english() {
        assert_eq!(from_tag("zh"), ZH);
        assert_eq!(from_tag("ZH"), ZH);
        assert_eq!(from_tag("en"), EN);
        assert_eq!(from_tag("fr"), EN);
        assert_eq!(tag(ZH), "zh");
        assert_eq!(tag(EN), "en");
        set(from_tag(tag(detect())));
        assert_eq!(current(), detect());
    }
}

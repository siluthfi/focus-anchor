//! Tiny i18n layer: every user-facing string in English and Indonesian.
//!
//! `set_language("auto" | "en" | "id")` picks the active language ("auto" follows the OS).
//! `tr(key, &[("name", value)])` formats `{name}` placeholders; unknown keys return the key.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};

#[path = "strings.rs"]
mod strings;

pub const SUPPORTED: [&str; 2] = ["en", "id"];

static CURRENT: AtomicU8 = AtomicU8::new(0);

fn index_of(lang: &str) -> Option<u8> {
    match lang {
        "en" => Some(0),
        "id" => Some(1),
        _ => None,
    }
}

fn looks_indonesian(value: &str) -> bool {
    let v = value.to_ascii_lowercase();
    v.starts_with("id") || v.starts_with("in_") || v.starts_with("indonesian")
}

pub fn detect_system_language() -> &'static str {
    for var in ["FOCUS_ANCHOR_LANG", "LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Ok(val) = std::env::var(var) {
            if !val.is_empty() {
                return if looks_indonesian(&val) { "id" } else { "en" };
            }
        }
    }
    #[cfg(windows)]
    {
        // Primary language id 0x21 = Indonesian.
        let lang_id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        if (lang_id & 0x3FF) == 0x21 {
            return "id";
        }
    }
    "en"
}

pub fn resolve_language(setting: &str) -> &'static str {
    match setting.trim().to_ascii_lowercase().as_str() {
        "en" => "en",
        "id" => "id",
        _ => detect_system_language(),
    }
}

pub fn set_language(setting: &str) -> &'static str {
    let lang = resolve_language(setting);
    CURRENT.store(index_of(lang).unwrap_or(0), Ordering::Relaxed);
    lang
}

pub fn current_language() -> &'static str {
    SUPPORTED[CURRENT.load(Ordering::Relaxed) as usize]
}

fn lookup(key: &str, idx: u8) -> Option<&'static str> {
    strings::STRINGS.iter().find(|(k, _, _)| *k == key).map(|(_, en, id)| {
        let text = if idx == 1 { *id } else { *en };
        if text.is_empty() {
            *en
        } else {
            text
        }
    })
}

pub fn format(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Translate in the active language.
pub fn tr(key: &str, args: &[(&str, &str)]) -> String {
    tr_in(key, None, args)
}

/// Translate in a given language (`None` = active language).
pub fn tr_in(key: &str, lang: Option<&str>, args: &[(&str, &str)]) -> String {
    let idx = lang.and_then(index_of).unwrap_or_else(|| CURRENT.load(Ordering::Relaxed));
    match lookup(key, idx) {
        Some(text) => format(text, args),
        None => key.to_string(),
    }
}

/// Every string in the active language, for the web UI.
pub fn all_strings() -> HashMap<&'static str, &'static str> {
    let idx = CURRENT.load(Ordering::Relaxed);
    strings::STRINGS
        .iter()
        .map(|(k, en, id)| (*k, if idx == 1 && !id.is_empty() { *id } else { *en }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_falls_back() {
        assert_eq!(tr_in("hud.parked", Some("id"), &[("n", "2")]), "+2 diparkir");
        assert_eq!(tr_in("hud.parked", Some("en"), &[("n", "2")]), "+2 parked");
        assert_eq!(tr_in("missing.key", Some("en"), &[]), "missing.key");
    }

    #[test]
    fn every_key_is_unique() {
        let mut seen = std::collections::HashSet::new();
        for (k, _, _) in strings::STRINGS {
            assert!(seen.insert(*k), "duplicate key {k}");
        }
    }
}

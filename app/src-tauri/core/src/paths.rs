//! Per-platform locations for data, config and cache files (same layout as the Python app).
//!
//! Windows: data in `%LOCALAPPDATA%\focus-anchor`, config in `%APPDATA%\focus-anchor`.
//! Linux: XDG directories. The BB bridge file lives in `~/.cache` on every OS because the
//! BB plugin writes it there. Every path can be overridden with an environment variable.

use std::env;
use std::path::PathBuf;

pub const APP_NAME: &str = "focus-anchor";

pub fn home() -> PathBuf {
    env::var_os("USERPROFILE")
        .filter(|_| cfg!(windows))
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn env_dir(var: &str) -> Option<PathBuf> {
    env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn data_dir() -> PathBuf {
    if cfg!(windows) {
        env_dir("LOCALAPPDATA")
            .unwrap_or_else(|| home().join("AppData").join("Local"))
            .join(APP_NAME)
    } else {
        env_dir("XDG_DATA_HOME")
            .unwrap_or_else(|| home().join(".local").join("share"))
            .join(APP_NAME)
    }
}

pub fn config_dir() -> PathBuf {
    if cfg!(windows) {
        env_dir("APPDATA")
            .unwrap_or_else(|| home().join("AppData").join("Roaming"))
            .join(APP_NAME)
    } else {
        env_dir("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home().join(".config"))
            .join(APP_NAME)
    }
}

pub fn cache_dir() -> PathBuf {
    env_dir("XDG_CACHE_HOME").unwrap_or_else(|| home().join(".cache"))
}

pub fn pets_dir() -> PathBuf {
    match env_dir("CODEX_HOME") {
        Some(codex) => codex.join("pets"),
        None => home().join(".codex").join("pets"),
    }
}

pub fn db_path() -> PathBuf {
    env_dir("FOCUS_ANCHOR_DB").unwrap_or_else(|| data_dir().join("data.db"))
}

pub fn bridge_path() -> PathBuf {
    env_dir("FOCUS_ANCHOR_BB_STATE").unwrap_or_else(|| cache_dir().join("focus-anchor-bb.json"))
}

pub fn bb_open_config_path() -> PathBuf {
    config_dir().join("bb-open.json")
}

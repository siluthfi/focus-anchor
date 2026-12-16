use crate::activity as sessions;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
use fs2::FileExt;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
const EVENTS: [&str; 9] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "StopFailure",
    "Notification",
    "SessionEnd",
];
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
pub fn install(settings: &Path, executable: &Path) -> Result<PathBuf> {
    let old = match fs::read(settings) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => b"{}".to_vec(),
        Err(e) => return Err(e.into()),
    };
    let mut value: Value = serde_json::from_slice(&old)?;
    if !value.is_object() {
        return Err("Claude settings.json must be an object".into());
    }
    if value.get("hooks").is_none() {
        value["hooks"] = json!({});
    }
    let hooks = value["hooks"].as_object_mut().ok_or("Invalid Claude hooks format")?;
    let mut changed = false;
    for event in EVENTS {
        let executable_path = executable.to_string_lossy();
        let command_path = if cfg!(windows) {
            executable_path.replace('\\', "/")
        } else {
            executable_path.into_owned()
        };
        let command = format!("{} --emit-claude {event}", quote(&command_path));
        let entries = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or("Invalid Claude event format")?;
        let present = entries.iter().any(|entry| {
            entry["hooks"]
                .as_array()
                .is_some_and(|items| items.iter().any(|hook| hook["command"] == command))
        });
        if !present {
            entries.push(json!({"hooks":[{"type":"command","command":command,"timeout":2}]}));
            changed = true;
        }
    }
    if !changed {
        return Ok(settings.to_owned());
    }
    fs::create_dir_all(settings.parent().ok_or("Invalid Claude folder")?)?;
    if settings.exists() {
        let backup = settings.with_extension(format!(
            "before-focus-anchor-{}.bak",
            chrono::Local::now().timestamp_millis()
        ));
        let mut file = OpenOptions::new().write(true).create_new(true).open(backup)?;
        file.write_all(&old)?;
    }
    let temp = settings.with_extension("focus-anchor.tmp");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    file.write_all(&serde_json::to_vec_pretty(&value)?)?;
    file.sync_all()?;
    fs::rename(temp, settings)?;
    Ok(settings.to_owned())
}
pub fn default_settings() -> PathBuf {
    crate::paths::home().join(".claude/settings.json")
}
pub fn emit(event: &str) -> Result<()> {
    if !EVENTS.contains(&event) {
        return Ok(());
    }
    let mut bytes = vec![];
    std::io::stdin().take(131073).read_to_end(&mut bytes)?;
    if bytes.len() > 131072 {
        return Ok(());
    }
    let input: Value = serde_json::from_slice(&bytes)?;
    let mut value = json!({"ts":sessions::now()*1000,"event":event});
    for key in [
        "session_id",
        "cwd",
        "tool_name",
        "notification_type",
        "message",
        "prompt",
    ] {
        if let Some(text) = input[key].as_str() {
            value[key] = json!(sessions::short(text, if key == "prompt" { 160 } else { 240 }));
        }
    }
    let dir = sessions::cache_dir();
    fs::create_dir_all(&dir)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("claude-events.lock"))?;
    lock.lock_exclusive()?;
    let path = dir.join("claude-events.jsonl");
    if fs::metadata(&path).is_ok_and(|m| m.len() > 524288) {
        let text = fs::read_to_string(&path)?;
        let lines = text
            .lines()
            .rev()
            .take(300)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, lines + "\n")?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    writeln!(file, "{value}")?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_settings_and_is_idempotent() {
        let root = std::env::temp_dir().join(format!("achor-hooks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let file = root.join("settings.json");
        fs::write(
            &file,
            json!({"model":"existing","hooks":{"Stop":[{"hooks":[{"type":"command","command":"existing-hook"}]}]}})
                .to_string(),
        )
        .unwrap();
        install(&file, Path::new("/tmp/a b/focus-anchor")).unwrap();
        let once = fs::read(&file).unwrap();
        install(&file, Path::new("/tmp/a b/focus-anchor")).unwrap();
        assert_eq!(fs::read(&file).unwrap(), once);
        let v: Value = serde_json::from_slice(&once).unwrap();
        assert_eq!(v["model"], "existing");
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        fs::remove_dir_all(root).unwrap();
    }
}

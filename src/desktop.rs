#[path = "desktop_accessibility.rs"]
mod accessibility;
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ClientMessageData, ClientMessageEvent, ConnectionExt, EventMask},
};
#[derive(Clone, Default)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub class: String,
}
pub fn active() -> Option<WindowInfo> {
    let fallback = accessibility::active();
    active_x11()
        .filter(|window| !window.title.is_empty() && !window.class.is_empty())
        .or(fallback)
}
fn active_x11() -> Option<WindowInfo> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen].root;
    let atom = conn
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let property = conn
        .get_property(false, root, atom, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let id = property.value32()?.next()?;
    let title_atom = conn
        .intern_atom(false, b"_NET_WM_NAME")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let title = conn
        .get_property(false, id, title_atom, AtomEnum::ANY, 0, 256)
        .ok()?
        .reply()
        .ok()?
        .value;
    let class = conn
        .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 128)
        .ok()?
        .reply()
        .ok()?
        .value;
    Some(WindowInfo {
        id,
        title: String::from_utf8_lossy(&title).into_owned(),
        class: String::from_utf8_lossy(&class).replace('\0', " "),
    })
}
pub fn activate(id: u32) -> Result<(), String> {
    if id >= 0x8000_0000 {
        return accessibility::activate(id);
    }
    let (conn, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let root = conn.setup().roots[screen].root;
    let atom = conn
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?
        .atom;
    let event = ClientMessageEvent::new(32, id, atom, ClientMessageData::from([2, 0, 0, 0, 0]));
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
    .map_err(|e| e.to_string())?;
    conn.flush().map_err(|e| e.to_string())
}

fn autostart_path() -> std::path::PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    config.join("autostart/focus-anchor.desktop")
}
pub fn autostart_enabled() -> bool {
    std::fs::read_to_string(autostart_path()).is_ok_and(|entry| {
        !entry.lines().any(|line| {
            matches!(
                line.trim(),
                "Hidden=true" | "X-GNOME-Autostart-enabled=false"
            )
        })
    })
}
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    write_autostart(
        &autostart_path(),
        &std::env::current_exe().map_err(|e| e.to_string())?,
        enabled,
    )
}
fn write_autostart(
    path: &std::path::Path,
    executable: &std::path::Path,
    enabled: bool,
) -> Result<(), String> {
    if !enabled {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
    }
    let executable = executable
        .to_str()
        .ok_or("Startup executable path is not valid UTF-8")?;
    if executable.contains(['\n', '\r', '\0']) {
        return Err("Invalid startup executable path".into());
    }
    let quoted = executable
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('%', "%%");
    let parent = path.parent().ok_or("Invalid startup directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let entry = gtk::glib::KeyFile::new();
    let exec = format!("\"{quoted}\"");
    for (key, value) in [
        ("Type", "Application"),
        ("Name", "Anchor"),
        ("Comment", "Task and focus manager"),
        ("Exec", exec.as_str()),
    ] {
        entry.set_string("Desktop Entry", key, value);
    }
    entry.set_boolean("Desktop Entry", "Terminal", false);
    entry.set_boolean("Desktop Entry", "X-GNOME-Autostart-enabled", true);
    let temporary = path.with_extension("desktop.tmp");
    std::fs::write(&temporary, entry.to_data().as_bytes())
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    #[test]
    fn startup_entry_can_be_enabled_and_disabled_without_touching_other_apps() {
        let folder = std::env::temp_dir().join(format!(
            "anchor-startup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("focus-anchor.desktop");
        let other = folder.join("other.desktop");
        std::fs::write(&other, "keep").unwrap();
        write_autostart(&path, &std::env::current_exe().unwrap(), true).unwrap();
        let keyfile = gtk::glib::KeyFile::new();
        keyfile
            .load_from_file(&path, gtk::glib::KeyFileFlags::NONE)
            .unwrap();
        assert_eq!(
            keyfile.string("Desktop Entry", "Type").unwrap(),
            "Application"
        );
        assert!(
            keyfile
                .boolean("Desktop Entry", "X-GNOME-Autostart-enabled")
                .unwrap()
        );
        let special = std::path::Path::new("/tmp/Anchor $work`100% \"test\".exe");
        write_autostart(&path, special, true).unwrap();
        keyfile
            .load_from_file(&path, gtk::glib::KeyFileFlags::NONE)
            .unwrap();
        let exec = keyfile.string("Desktop Entry", "Exec").unwrap();
        let args = gtk::glib::shell_parse_argv(exec.as_str()).unwrap();
        assert_eq!(args.len(), 1);
        assert_eq!(
            args[0].to_str().unwrap(),
            special.to_str().unwrap().replace('%', "%%")
        );
        write_autostart(&path, &std::env::current_exe().unwrap(), false).unwrap();
        write_autostart(&path, &std::env::current_exe().unwrap(), false).unwrap();
        assert!(!path.exists());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "keep");
        assert!(write_autostart(&path, std::path::Path::new("/tmp/bad\npath"), true).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}

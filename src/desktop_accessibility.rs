//! Wayland window titles through the desktop accessibility bus, off the UI thread.
use super::WindowInfo;
use gtk::{gio, glib, prelude::*};
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

type Target = (String, glib::variant::ObjectPath);
#[derive(Default)]
struct Snapshot {
    active: Option<(WindowInfo, Instant)>,
    targets: HashMap<u32, Target>,
    requested: Option<Instant>,
}
static SNAPSHOT: OnceLock<Mutex<Snapshot>> = OnceLock::new();

fn call(
    conn: &gio::DBusConnection,
    target: &Target,
    interface: &str,
    method: &str,
    args: Option<&glib::Variant>,
) -> Option<glib::Variant> {
    conn.call_sync(
        Some(&target.0),
        target.1.as_str(),
        interface,
        method,
        args,
        None,
        gio::DBusCallFlags::NONE,
        150,
        gio::Cancellable::NONE,
    )
    .ok()
}
fn connect() -> Option<gio::DBusConnection> {
    let session = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let target = (
        "org.a11y.Bus".into(),
        glib::variant::ObjectPath::try_from("/org/a11y/bus").ok()?,
    );
    let reply = call(&session, &target, "org.a11y.Bus", "GetAddress", None)?;
    let (address,) = reply.get::<(String,)>()?;
    gio::DBusConnection::for_address_sync(
        &address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None::<&gio::DBusAuthObserver>,
        gio::Cancellable::NONE,
    )
    .ok()
}
fn children(conn: &gio::DBusConnection, target: &Target) -> Vec<Target> {
    call(
        conn,
        target,
        "org.a11y.atspi.Accessible",
        "GetChildren",
        None,
    )
    .and_then(|value| value.get::<(Vec<Target>,)>())
    .map(|value| value.0)
    .unwrap_or_default()
}
fn name(conn: &gio::DBusConnection, target: &Target) -> Option<String> {
    call(
        conn,
        target,
        "org.freedesktop.DBus.Properties",
        "Get",
        Some(&("org.a11y.atspi.Accessible", "Name").to_variant()),
    )?
    .child_value(0)
    .as_variant()?
    .get()
}
fn scan(conn: &gio::DBusConnection) -> Option<(WindowInfo, Target)> {
    let started = Instant::now();
    let registry = (
        "org.a11y.atspi.Registry".into(),
        glib::variant::ObjectPath::try_from("/org/a11y/atspi/accessible/root").ok()?,
    );
    for app in children(conn, &registry).into_iter().take(128) {
        for window in children(conn, &app).into_iter().take(32) {
            if started.elapsed() > Duration::from_millis(300) {
                return None;
            }
            let active = call(conn, &window, "org.a11y.atspi.Accessible", "GetState", None)
                .and_then(|value| value.get::<(Vec<u32>,)>())
                .is_some_and(|(state,)| state.first().is_some_and(|bits| bits & 2 != 0));
            if active {
                let title = name(conn, &window)?;
                if title.is_empty() {
                    continue;
                }
                return Some((
                    WindowInfo {
                        id: 0,
                        title,
                        class: name(conn, &app).unwrap_or_default(),
                    },
                    window,
                ));
            }
        }
    }
    None
}
pub fn active() -> Option<WindowInfo> {
    std::env::var_os("WAYLAND_DISPLAY")?;
    let shared = SNAPSHOT.get_or_init(|| {
        std::thread::spawn(|| {
            let mut conn = None;
            loop {
                let requested = SNAPSHOT
                    .get()
                    .and_then(|shared| shared.lock().ok()?.requested)
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(3));
                if !requested {
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                if conn.as_ref().is_none_or(gio::DBusConnection::is_closed) {
                    conn = connect();
                }
                let found = conn.as_ref().and_then(scan);
                if let Some(shared) = SNAPSHOT.get() {
                    let mut snapshot = shared.lock().unwrap_or_else(|e| e.into_inner());
                    snapshot.active = found.map(|(mut info, target)| {
                        info.id = snapshot
                            .targets
                            .iter()
                            .find_map(|(id, value)| (value == &target).then_some(*id))
                            .unwrap_or_else(|| {
                                // X11 resource IDs occupy the lower half; these IDs are session-local.
                                let mut hash = DefaultHasher::new();
                                target.hash(&mut hash);
                                let mut id = hash.finish() as u32 | 0x8000_0000;
                                while snapshot.targets.contains_key(&id) {
                                    id = id.wrapping_add(1) | 0x8000_0000;
                                }
                                if snapshot.targets.len() >= 128 {
                                    snapshot.targets.clear();
                                }
                                snapshot.targets.insert(id, target);
                                id
                            });
                        (info, Instant::now())
                    });
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        Mutex::new(Snapshot::default())
    });
    let mut snapshot = shared.lock().ok()?;
    snapshot.requested = Some(Instant::now());
    snapshot
        .active
        .as_ref()
        .filter(|(_, observed)| observed.elapsed() < Duration::from_secs(3))
        .map(|(window, _)| window.clone())
}
pub fn activate(id: u32) -> Result<(), String> {
    let target = SNAPSHOT
        .get()
        .and_then(|snapshot| snapshot.lock().ok()?.targets.get(&id).cloned())
        .ok_or("Work window is no longer available. Open it once to reconnect.")?;
    let conn = connect().ok_or("Desktop accessibility is unavailable")?;
    let focused = call(
        &conn,
        &target,
        "org.a11y.atspi.Component",
        "GrabFocus",
        None,
    )
    .and_then(|reply| reply.get::<(bool,)>())
    .is_some_and(|(focused,)| focused);
    if focused {
        Ok(())
    } else {
        Err("This app does not allow returning to its window. Switch back manually.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a focused app on the user's accessibility desktop bus"]
    fn wayland_accessibility_live_probe() {
        let conn = connect().expect("accessibility bus");
        let (window, _) = scan(&conn).expect("accessible active window");
        assert!(!window.title.is_empty());
        assert!(!window.class.is_empty());
        println!("Accessible active app: {}; title available", window.class);
    }
}

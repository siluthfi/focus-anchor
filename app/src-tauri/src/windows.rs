//! Window factory. Every window loads the same `index.html`; an initialization script tells
//! the page which view to render and with which params (`window.__FA__`).

use std::sync::atomic::{AtomicU32, Ordering};

use focus_anchor_core::store::parse_pos;
use serde_json::json;
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

static SEQ: AtomicU32 = AtomicU32::new(0);

struct Spec {
    width: f64,
    height: f64,
    /// Native frame + taskbar entry (only the queue window).
    framed: bool,
    on_top: bool,
    /// Keep one instance: raise it instead of opening a second one.
    single: bool,
}

fn spec(kind: &str) -> Spec {
    let dialog = |width: f64, height: f64| Spec {
        width,
        height,
        framed: false,
        on_top: true,
        single: false,
    };
    match kind {
        "hud" => Spec {
            width: 404.0,
            height: 120.0,
            framed: false,
            on_top: true,
            single: true,
        },
        "pet" => Spec {
            width: 268.0,
            height: 80.0,
            framed: false,
            on_top: true,
            single: true,
        },
        "queue" => Spec {
            width: 620.0,
            height: 580.0,
            framed: true,
            on_top: false,
            single: true,
        },
        "overlay" => Spec {
            single: true,
            ..dialog(496.0, 260.0)
        },
        "timebox" => Spec {
            single: true,
            ..dialog(500.0, 200.0)
        },
        "pets" => dialog(460.0, 460.0),
        "activity" => dialog(560.0, 520.0),
        "calendar" => dialog(560.0, 600.0),
        "capture" => dialog(520.0, 320.0),
        "step" => dialog(460.0, 180.0),
        "notes" => dialog(540.0, 460.0),
        "edit" => dialog(520.0, 420.0),
        "details" => dialog(460.0, 480.0),
        "subtasks" => dialog(480.0, 380.0),
        "threads" => dialog(540.0, 500.0),
        _ => dialog(480.0, 300.0),
    }
}

fn find(app: &AppHandle, kind: &str) -> Vec<WebviewWindow> {
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| label == kind || label.starts_with(&format!("{kind}-")))
        .map(|(_, w)| w)
        .collect()
}

pub fn close(app: &AppHandle, kind: &str) {
    for w in find(app, kind) {
        let _ = w.close();
    }
}

pub fn exists(app: &AppHandle, kind: &str) -> bool {
    !find(app, kind).is_empty()
}

/// Is a logical point inside any monitor? (positions saved by an older layout may be off-screen)
fn on_screen(app: &AppHandle, x: f64, y: f64) -> bool {
    app.available_monitors()
        .map(|mons| {
            mons.iter().any(|m| {
                let s = m.scale_factor();
                let p = m.position().to_logical::<f64>(s);
                let z = m.size().to_logical::<f64>(s);
                x >= p.x && y >= p.y && x < p.x + z.width - 40.0 && y < p.y + z.height - 40.0
            })
        })
        .unwrap_or(false)
}

fn default_position(app: &AppHandle, kind: &str, sp: &Spec) -> Option<(f64, f64)> {
    let mon = app.primary_monitor().ok().flatten()?;
    let s = mon.scale_factor();
    let p = mon.position().to_logical::<f64>(s);
    let z = mon.size().to_logical::<f64>(s);
    match kind {
        "hud" => Some((p.x + z.width - sp.width - 20.0, p.y + 18.0)),
        "pet" => Some((
            p.x + z.width - sp.width - 20.0,
            p.y + z.height - sp.height - 140.0,
        )),
        _ => None,
    }
}

/// Open a window of `kind`. Dialogs replace an older copy; single windows are raised and
/// receive the new params as an `fa://params` event.
pub fn open(
    app: &AppHandle,
    kind: &str,
    params: &[(&str, String)],
    saved_pos: Option<String>,
) -> Option<WebviewWindow> {
    let sp = spec(kind);
    let param_obj: serde_json::Map<String, serde_json::Value> = params
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v)))
        .collect();

    if sp.single {
        if let Some(existing) = find(app, kind).into_iter().next() {
            let _ = app.emit_to(existing.label(), "fa://params", &param_obj);
            if kind != "hud" && kind != "pet" {
                let _ = existing.show();
                let _ = existing.unminimize();
                let _ = existing.set_focus();
            }
            return Some(existing);
        }
    } else {
        close(app, kind);
    }

    let label = if sp.single {
        kind.to_string()
    } else {
        format!("{kind}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
    };
    let boot = json!({ "view": kind, "params": param_obj });
    let script = format!("window.__FA__ = {boot};");
    let title = if kind == "queue" {
        focus_anchor_core::i18n::tr("queue.title", &[])
    } else {
        "Focus Anchor".to_string()
    };

    let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title(title)
        .inner_size(sp.width, sp.height)
        .visible(false)
        .always_on_top(sp.on_top)
        .initialization_script(&script);

    if sp.framed {
        builder = builder
            .min_inner_size(520.0, 420.0)
            .theme(Some(tauri::Theme::Dark))
            .resizable(true);
    } else {
        builder = builder
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .resizable(false)
            .skip_taskbar(true)
            .focused(kind != "hud" && kind != "pet");
    }

    let pos = saved_pos
        .as_deref()
        .and_then(parse_pos)
        .map(|(x, y)| (x as f64, y as f64))
        .filter(|(x, y)| on_screen(app, *x, *y))
        .or_else(|| default_position(app, kind, &sp));
    if let Some((x, y)) = pos {
        builder = builder.position(x, y);
    } else if !sp.framed {
        builder = builder.center();
    }

    builder.build().ok()
}

/// Saved positions are logical pixels so they survive DPI changes.
pub fn logical_pos(
    window: &tauri::Window,
    pos: &tauri::PhysicalPosition<i32>,
) -> LogicalPosition<f64> {
    pos.to_logical(window.scale_factor().unwrap_or(1.0))
}

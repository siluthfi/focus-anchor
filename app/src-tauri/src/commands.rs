//! Commands called by the web UI. All are async so window creation never blocks the event loop
//! (a sync command that builds a window deadlocks on Windows).

use std::collections::HashMap;

use focus_anchor_core::bb::BBThread;
use focus_anchor_core::i18n::{all_strings, current_language, tr};
use focus_anchor_core::pets::discover_pets;
use focus_anchor_core::store::{
    extract_thread_id, iso_week_label, local_now, start_of_today, start_of_week,
};
use focus_anchor_core::{Subtask, Task, TaskThreadLink};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_updater::UpdaterExt;

use crate::controller::{Controller, Effect, HudView};
use crate::{bb_io, winsys};

type Res<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[derive(Serialize)]
pub struct TaskCard {
    #[serde(flatten)]
    pub task: Task,
    pub subtasks: Vec<Subtask>,
    pub links: Vec<TaskThreadLink>,
}

#[derive(Serialize)]
pub struct QueueView {
    pub today: Vec<TaskCard>,
    pub inbox: Vec<TaskCard>,
    pub max_active: i64,
    pub done_today: usize,
}

#[derive(Serialize)]
pub struct DayGroup {
    pub day: String,
    pub tasks: Vec<TaskCard>,
}

#[derive(Serialize)]
pub struct DoneView {
    pub groups: Vec<DayGroup>,
    pub count: usize,
}

fn card(store: &focus_anchor_core::Store, task: Task) -> TaskCard {
    TaskCard {
        subtasks: store.list_subtasks(task.id).unwrap_or_default(),
        links: store.list_task_threads(task.id).unwrap_or_default(),
        task,
    }
}

// ---------------------------------------------------------------------------- boot & HUD

#[tauri::command(rename_all = "snake_case")]
pub async fn boot(ctl: State<'_, Controller>) -> Res<Value> {
    let inner = ctl.lock();
    Ok(json!({
        "lang": current_language(),
        "strings": all_strings(),
        "version": env!("CARGO_PKG_VERSION"),
        "settings": inner.store.all_settings(),
    }))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn hud_view(ctl: State<'_, Controller>) -> Res<HudView> {
    Ok(ctl.hud_view())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn toggle_focus(app: AppHandle, ctl: State<'_, Controller>) -> Res<()> {
    ctl.act(&app, |i, fx| i.toggle_focus(fx));
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn complete_active(app: AppHandle, ctl: State<'_, Controller>) -> Res<()> {
    ctl.act(&app, |i, fx| i.complete_active(fx));
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn set_task_progress(
    app: AppHandle,
    ctl: State<'_, Controller>,
    id: Option<i64>,
) -> Res<()> {
    ctl.act(&app, |inner, _| inner.set_progress(id))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn complete_task(app: AppHandle, ctl: State<'_, Controller>, id: i64) -> Res<()> {
    ctl.act(&app, |i, fx| i.complete_task(id, fx));
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn return_to_work(app: AppHandle, ctl: State<'_, Controller>) -> Res<()> {
    ctl.act(&app, |i, fx| i.return_to_work(fx));
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn toggle_compact(app: AppHandle, ctl: State<'_, Controller>) -> Res<()> {
    ctl.act(&app, |i, _| {
        i.compact = !i.compact;
        let _ = i
            .store
            .set_setting("hud_compact", if i.compact { "1" } else { "0" });
    });
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn toggle_pet(app: AppHandle, ctl: State<'_, Controller>) -> Res<()> {
    ctl.act(&app, |i, fx| i.toggle_pet(fx));
    Ok(())
}

/// Open a window: capture (sela), queue (tab), step, notes/edit/subtasks/threads (task_id).
#[tauri::command(rename_all = "snake_case")]
pub async fn open_window(
    app: AppHandle,
    kind: String,
    mut params: HashMap<String, String>,
) -> Res<()> {
    if kind == "queue" {
        params.entry("tab".into()).or_insert_with(|| "today".into());
    }
    if kind == "calendar" || kind == "activity" {
        params.insert("tab".into(), kind.clone());
    }
    let kind: &'static str = match kind.as_str() {
        "capture" => "capture",
        "queue" => "queue",
        "step" => "step",
        "notes" => "notes",
        "edit" => "edit",
        "details" => "details",
        "subtasks" => "subtasks",
        "threads" => "threads",
        "pets" => "pets",
        "activity" => "queue",
        "calendar" => "queue",
        other => return Err(format!("unknown window {other}")),
    };
    let params: Vec<(&'static str, String)> = params
        .into_iter()
        .filter_map(|(k, v)| {
            let key: &'static str = match k.as_str() {
                "sela" => "sela",
                "tab" => "tab",
                "task_id" => "task_id",
                "date" => "date",
                "just" => "just",
                _ => return None,
            };
            Some((key, v))
        })
        .collect();
    crate::run_effects(&app, vec![Effect::Open(kind, params)]);
    Ok(())
}

// ---------------------------------------------------------------------------- capture & dialogs

#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub async fn capture_task(
    app: AppHandle,
    ctl: State<'_, Controller>,
    title: String,
    kind: String,
    next_step: String,
    due_time: String,
    description: String,
    as_sela: bool,
    to_inbox: bool,
    scheduled_date: Option<String>,
    images: Option<Vec<focus_anchor_core::attachments::TaskImage>>,
) -> Res<()> {
    ctl.act(&app, |i, _| {
        i.capture_task(
            &title,
            &kind,
            &next_step,
            &due_time,
            &description,
            as_sela,
            to_inbox,
            scheduled_date.as_deref().unwrap_or(""),
            images.as_deref().unwrap_or(&[]),
        )
    })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn get_task(ctl: State<'_, Controller>, id: i64) -> Res<Option<TaskCard>> {
    let inner = ctl.lock();
    Ok(inner
        .store
        .get_task(id)
        .map_err(err)?
        .map(|t| card(&inner.store, t)))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn task_images(
    ctl: State<'_, Controller>,
    id: i64,
) -> Res<Vec<focus_anchor_core::attachments::TaskImage>> {
    ctl.lock().store.task_images(id).map_err(err)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn active_task(ctl: State<'_, Controller>) -> Res<Option<Task>> {
    Ok(ctl.lock().store.get_active_task().map_err(err)?)
}

#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub async fn update_task(
    app: AppHandle,
    ctl: State<'_, Controller>,
    id: i64,
    title: Option<String>,
    kind: Option<String>,
    next_step: Option<String>,
    due_time: Option<String>,
    description: Option<String>,
    scheduled_date: Option<String>,
    images: Option<Vec<focus_anchor_core::attachments::TaskImage>>,
) -> Res<()> {
    if let Some(date) = &scheduled_date {
        focus_anchor_core::calendar::validate_date(date).map_err(err)?;
    }
    if let Some(images) = &images {
        focus_anchor_core::attachments::validate(images).map_err(err)?;
    }
    ctl.act(&app, |i, _| {
        let edit =
            |store: &mut focus_anchor_core::Store| -> focus_anchor_core::store::Result<(i64, ())> {
                store.update_task(
                    id,
                    title.as_deref(),
                    kind.as_deref(),
                    next_step.as_deref(),
                    due_time.as_deref(),
                    description.as_deref(),
                )?;
                if let Some(date) = &scheduled_date {
                    store.schedule_task(id, date)?;
                }
                Ok((id, ()))
            };
        if let Some(images) = &images {
            i.store.with_images(images, edit).map_err(err)?;
        } else {
            edit(&mut i.store).map_err(err)?;
        }
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn save_done_notes(
    app: AppHandle,
    ctl: State<'_, Controller>,
    id: i64,
    problem: String,
    solution: String,
    action: String,
) -> Res<()> {
    ctl.act(&app, |i, _| {
        i.store
            .update_done_notes(id, &problem, &solution, &action)
            .map_err(err)?;
        i.flash(tr("banner.notes_saved", &[]), 3.0);
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn add_subtask(
    app: AppHandle,
    ctl: State<'_, Controller>,
    task_id: i64,
    title: String,
) -> Res<()> {
    ctl.act(&app, |i, _| {
        i.store
            .add_subtask(task_id, &title)
            .map(|_| ())
            .map_err(err)
    })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn toggle_subtask(app: AppHandle, ctl: State<'_, Controller>, id: i64) -> Res<()> {
    ctl.act(&app, |i, _| {
        i.store.toggle_subtask(id).map(|_| ()).map_err(err)
    })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn delete_subtask(app: AppHandle, ctl: State<'_, Controller>, id: i64) -> Res<()> {
    ctl.act(&app, |i, _| i.store.delete_subtask(id).map_err(err))
}

#[derive(Serialize)]
pub struct LinkResult {
    /// "bad" | "linked" | "fetching"
    pub status: String,
    pub title: String,
    pub id: String,
}

/// Link a pasted reference (`thr_…`, `@thread:thr_…` or a URL). Unknown titles are fetched from BB.
#[tauri::command(rename_all = "snake_case")]
pub async fn link_thread(
    app: AppHandle,
    ctl: State<'_, Controller>,
    task_id: i64,
    raw: String,
    title: Option<String>,
) -> Res<LinkResult> {
    let Some(tid) = extract_thread_id(&raw) else {
        return Ok(LinkResult {
            status: "bad".into(),
            title: String::new(),
            id: String::new(),
        });
    };
    let result = ctl.act(&app, |i, fx| {
        let known: Option<String> = title.clone().filter(|t| !t.trim().is_empty()).or_else(|| {
            i.bb.active
                .iter()
                .chain(&i.bb.recent_threads)
                .find(|t| t.id == tid)
                .map(|t| t.title.clone())
        });
        let name = known.unwrap_or_else(|| tid.clone());
        let _ = i.store.link_thread(task_id, &tid, &name);
        if name == tid {
            fx.push(Effect::Resolve(vec![tid.clone()]));
            LinkResult {
                status: "fetching".into(),
                title: name,
                id: tid.clone(),
            }
        } else {
            LinkResult {
                status: "linked".into(),
                title: name,
                id: tid.clone(),
            }
        }
    });
    Ok(result)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn unlink_thread(
    app: AppHandle,
    ctl: State<'_, Controller>,
    task_id: i64,
    thread_id: String,
) -> Res<()> {
    ctl.act(&app, |i, _| {
        i.store.unlink_thread(task_id, &thread_id).map_err(err)
    })
}

/// Running + recent BB threads (deduplicated), for the link picker.
#[tauri::command(rename_all = "snake_case")]
pub async fn bb_threads(ctl: State<'_, Controller>) -> Res<Vec<BBThread>> {
    let inner = ctl.lock();
    let mut seen = std::collections::HashSet::new();
    Ok(inner
        .bb
        .active
        .iter()
        .chain(&inner.bb.recent_threads)
        .filter(|t| seen.insert(t.id.clone()))
        .cloned()
        .collect())
}

/// Bring the BB window forward, optionally asking the plugin to open a thread first.
#[tauri::command(rename_all = "snake_case")]
pub async fn open_bb(
    app: AppHandle,
    ctl: State<'_, Controller>,
    thread_id: Option<String>,
) -> Res<()> {
    if let Some(tid) = thread_id.as_deref() {
        bb_io::open_bb_thread(tid);
    }
    let activated = winsys::find_bb_window_id()
        .map(winsys::activate_window)
        .unwrap_or(false);
    ctl.act(&app, |i, _| {
        let key = match (activated, thread_id.is_some()) {
            (true, true) => "banner.opening_thread",
            (true, false) => "banner.focus_bb",
            (false, true) => "banner.routing_thread",
            (false, false) => "banner.bb_not_found",
        };
        i.flash(tr(key, &[]), 3.0);
    });
    Ok(())
}

// ---------------------------------------------------------------------------- timebox & overlay

#[tauri::command(rename_all = "snake_case")]
pub async fn timebox_action(
    app: AppHandle,
    ctl: State<'_, Controller>,
    action: String,
    task_id: i64,
    breadcrumb: String,
) -> Res<()> {
    ctl.act(&app, |i, fx| match action.as_str() {
        "done" => i.complete_active(fx),
        "rotate" => i.rotate_task(&breadcrumb),
        _ => i.extend_timebox(task_id, &breadcrumb),
    });
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn overlay_action(app: AppHandle, ctl: State<'_, Controller>, action: String) -> Res<()> {
    ctl.act(&app, |i, fx| match action.as_str() {
        "back" => i.return_to_work(fx),
        "capture" => {
            i.snooze();
            fx.push(Effect::Close("overlay"));
            fx.push(Effect::Open("capture", vec![]));
        }
        _ => {
            i.snooze();
            fx.push(Effect::Close("overlay"));
            i.flash(tr("banner.snoozed", &[]), 3.0);
        }
    });
    Ok(())
}

// ---------------------------------------------------------------------------- queue

#[tauri::command(rename_all = "snake_case")]
pub async fn queue_view(ctl: State<'_, Controller>) -> Res<QueueView> {
    let inner = ctl.lock();
    let s = &inner.store;
    let today = s
        .list_tasks("today")
        .map_err(err)?
        .into_iter()
        .map(|t| card(s, t))
        .collect();
    let inbox = s
        .list_tasks("inbox")
        .map_err(err)?
        .into_iter()
        .map(|t| card(s, t))
        .collect();
    Ok(QueueView {
        today,
        inbox,
        max_active: s.get_int_setting("max_active_today", 3),
        done_today: s
            .list_completed_since(Some(start_of_today(local_now())))
            .map_err(err)?
            .len(),
    })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn done_view(ctl: State<'_, Controller>, scope: String) -> Res<DoneView> {
    let inner = ctl.lock();
    let s = &inner.store;
    let now = local_now();
    let since = match scope.as_str() {
        "all" => None,
        "today" => Some(start_of_today(now)),
        _ => Some(start_of_week(now)),
    };
    let tasks = s.list_completed_since(since).map_err(err)?;
    let count = tasks.len();
    let mut groups: Vec<DayGroup> = Vec::new();
    for t in tasks {
        let day: String = t
            .completed_at
            .as_deref()
            .unwrap_or("")
            .chars()
            .take(10)
            .collect();
        let day = if day.is_empty() {
            "—".to_string()
        } else {
            day
        };
        match groups.last_mut() {
            Some(g) if g.day == day => g.tasks.push(card(s, t)),
            _ => groups.push(DayGroup {
                day,
                tasks: vec![card(s, t)],
            }),
        }
    }
    Ok(DoneView { groups, count })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn queue_op(
    app: AppHandle,
    ctl: State<'_, Controller>,
    op: String,
    id: i64,
    arg: Option<String>,
) -> Res<()> {
    ctl.act(&app, |i, _| {
        let s = &i.store;
        match op.as_str() {
            "up" => s.move_position(id, -1),
            "down" => s.move_position(id, 1),
            "top" => return i.focus_task(id),
            "bucket" => s.move_bucket(id, arg.as_deref().unwrap_or("today"), false),
            "delete" => s.delete_task(id),
            "sort" => s.sort_quick_wins_first(),
            _ => Ok(()),
        }
        .map_err(err)
    })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn quick_add(
    app: AppHandle,
    ctl: State<'_, Controller>,
    title: String,
    kind: String,
) -> Res<()> {
    ctl.act(&app, |i, _| {
        i.store
            .add_task(&title, &kind, "", "today", "", false, "")
            .map(|_| ())
            .map_err(err)
    })
}

fn markdown(ctl: &Controller, scope: &str) -> Res<String> {
    ctl.lock()
        .store
        .format_completed_markdown(scope, local_now(), None)
        .map_err(err)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn copy_markdown(
    app: AppHandle,
    ctl: State<'_, Controller>,
    scope: String,
) -> Res<String> {
    let md = markdown(&ctl, &scope)?;
    app.clipboard().write_text(md).map_err(err)?;
    Ok(tr("queue.copied", &[]))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn export_markdown(ctl: State<'_, Controller>, scope: String) -> Res<String> {
    let md = markdown(&ctl, &scope)?;
    let dir = ctl
        .lock()
        .store
        .path()
        .parent()
        .map(|p| p.join("reports"))
        .ok_or("no data dir")?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    let now = local_now();
    let date = now.format("%Y-%m-%d").to_string();
    let name = match scope.as_str() {
        "today" => tr("queue.export_today", &[("date", &date)]),
        "all" => tr("queue.export_all", &[("date", &date)]),
        _ => tr("queue.export_week", &[("week", &iso_week_label(now))]),
    };
    let out = dir.join(name);
    std::fs::write(&out, md).map_err(err)?;
    Ok(tr(
        "queue.exported",
        &[("path", &out.display().to_string())],
    ))
}

// ---------------------------------------------------------------------------- settings

#[tauri::command(rename_all = "snake_case")]
pub async fn settings_view(ctl: State<'_, Controller>) -> Res<Value> {
    let inner = ctl.lock();
    Ok(json!({
        "settings": inner.store.all_settings(),
        "pets": [],
        "pets_dir": "",
        "version": env!("CARGO_PKG_VERSION"),
        "windows": cfg!(windows),
    }))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn save_settings(
    app: AppHandle,
    ctl: State<'_, Controller>,
    values: HashMap<String, String>,
) -> Res<()> {
    ctl.act(&app, |i, fx| i.save_settings(&values, fx));
    Ok(())
}

// ---------------------------------------------------------------------------- pet

#[tauri::command(rename_all = "snake_case")]
pub async fn pet_init(ctl: State<'_, Controller>) -> Res<Value> {
    let inner = ctl.lock();
    let wanted = inner.store.get_setting("pet_id");
    let pets = discover_pets(None);
    let chosen = if wanted == "none" || !inner.store.get_bool_setting("pet_enabled") {
        None
    } else {
        pets.iter()
            .find(|p| p.id == wanted || p.id.ends_with(&format!(":{wanted}")))
            .or_else(|| pets.iter().find(|p| p.id == "default"))
    };
    let list: Vec<Value> = pets
        .iter()
        .map(|p| json!({ "id": p.id, "name": p.display_name, "source":p.source, "version":p.sprite_version, "columns":p.columns, "rows":p.rows, "claude_layout":p.claude_layout, "current": Some(&p.id) == chosen.map(|c| &c.id) }))
        .collect();
    let mut out = inner.pet_init();
    out["pet"] = match chosen {
        Some(p) => {
            json!({ "id": p.id, "name": p.display_name, "source":p.source, "version": p.sprite_version, "columns":p.columns, "rows":p.rows, "claude_layout":p.claude_layout })
        }
        None => Value::Null,
    };
    out["pets"] = json!(list);
    out["size"] = json!(inner
        .store
        .get_setting("pet_size")
        .parse::<u32>()
        .unwrap_or(48));
    Ok(out)
}

#[tauri::command]
pub async fn activity_sessions(
    ctl: State<'_, Controller>,
) -> Res<Vec<focus_anchor_core::activity::Session>> {
    Ok(ctl
        .activity
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone())
}

#[tauri::command]
pub async fn import_pet(app: AppHandle) -> Res<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .add_filter("Pet packages", &["json", "zip"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = file.into_path().map_err(err)?;
        let pet = focus_anchor_core::petpacks::import(
            &path,
            &focus_anchor_core::paths::data_dir().join("pets"),
        )
        .map_err(err)?;
        Ok(Some(pet.id))
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn setup_claude_hooks(app: AppHandle) -> Res<bool> {
    tauri::async_runtime::spawn_blocking(move || {
        let agreed = app
            .dialog()
            .message("Add Focus Anchor activity hooks to Claude? Existing settings will be preserved and backed up.")
            .title("Connect Claude")
            .buttons(tauri_plugin_dialog::MessageDialogButtons::OkCancel)
            .blocking_show();
        if agreed {
            let exe = std::env::current_exe().map_err(err)?;
            focus_anchor_core::hooks::install(&focus_anchor_core::hooks::default_settings(), &exe).map_err(err)?;
        }
        Ok(agreed)
    })
    .await
    .map_err(err)?
}

/// The chosen pet's spritesheet bytes (the page slices the atlas itself).
#[tauri::command(rename_all = "snake_case")]
pub async fn pet_sheet(id: String) -> Res<tauri::ipc::Response> {
    let pet = discover_pets(None)
        .into_iter()
        .find(|p| p.id == id)
        .ok_or("pet not found")?;
    let bytes = std::fs::read(&pet.spritesheet_path).map_err(err)?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn select_pet(app: AppHandle, ctl: State<'_, Controller>, id: String) -> Res<()> {
    if id != "none" && !discover_pets(None).iter().any(|pet| pet.id == id) {
        return Err("Pet not found".into());
    }
    ctl.act(&app, |i, fx| {
        if id != "none" {
            let _ = i.store.set_setting("pet_id", &id);
        }
        let _ = i
            .store
            .set_setting("pet_enabled", if id == "none" { "0" } else { "1" });
        fx.push(Effect::PetVisible(true));
        fx.push(Effect::Pet(json!({ "type": "reload" })));
    });
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pet_hide(app: AppHandle, ctl: State<'_, Controller>) -> Res<()> {
    ctl.act(&app, |i, fx| {
        let _ = i.store.set_setting("pet_enabled", "0");
        fx.push(Effect::PetVisible(false));
    });
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pet_reset_position(app: AppHandle) -> Res<()> {
    if let (Some(win), Ok(Some(mon))) = (app.get_webview_window("pet"), app.primary_monitor()) {
        let s = mon.scale_factor();
        let p = mon.position().to_logical::<f64>(s);
        let z = mon.size().to_logical::<f64>(s);
        let size = win.outer_size().map_err(err)?.to_logical::<f64>(s);
        let pos = tauri::LogicalPosition::new(
            p.x + z.width - size.width - 20.0,
            p.y + z.height - size.height - 140.0,
        );
        win.set_position(pos).map_err(err)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------- updates

#[tauri::command(rename_all = "snake_case")]
pub async fn check_update(app: AppHandle) -> Res<Option<String>> {
    let updater = app.updater().map_err(err)?;
    let update = updater.check().await.map_err(err)?;
    Ok(update.map(|u| u.version))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn install_update(app: AppHandle) -> Res<()> {
    let updater = app.updater().map_err(err)?;
    if let Some(update) = updater.check().await.map_err(err)? {
        update
            .download_and_install(|_, _| {}, || {})
            .await
            .map_err(err)?;
        app.restart();
    }
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn calendar_view(ctl: State<'_, Controller>, date: String, month: String) -> Res<Value> {
    let inner = ctl.lock();
    let tasks = inner
        .store
        .calendar_tasks(&date)
        .map_err(err)?
        .into_iter()
        .map(|task| card(&inner.store, task))
        .collect::<Vec<_>>();
    Ok(
        json!({"date":date,"tasks":tasks,"counts":inner.store.calendar_counts(&month).map_err(err)?}),
    )
}

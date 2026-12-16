use crate::{
    desktop, hooks,
    pets::{self, Sprite},
    sessions::{self, Session},
    store::{self, Result, Store, Task},
};
use gtk::{
    Orientation::{Horizontal, Vertical},
    gdk, glib, pango,
    prelude::*,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
fn class(widget: &impl IsA<gtk::Widget>, name: &str) {
    widget.style_context().add_class(name);
}
fn label(text: &str, style: &str) -> gtk::Label {
    let widget = gtk::Label::new(Some(text));
    widget.set_xalign(0.);
    widget.set_ellipsize(pango::EllipsizeMode::End);
    class(&widget, style);
    widget
}
fn hint(text: &str, style: &str) -> gtk::Label {
    let widget = label(text, style);
    widget.set_ellipsize(pango::EllipsizeMode::None);
    widget
}
fn done_note(task: &Task) -> &str {
    [&task.done_solution, &task.done_action, &task.done_problem]
        .into_iter()
        .find(|note| !note.is_empty())
        .map_or("", String::as_str)
}
fn age(observed: u64, now: u64) -> String {
    if observed == 0 {
        return String::new();
    }
    match now.saturating_sub(observed) {
        0..60 => "now".into(),
        s @ 60..3600 => format!("{}m", s / 60),
        s @ 3600..86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}
fn form_field(title: &str, widget: &impl IsA<gtk::Widget>, hint: Option<&str>) -> gtk::Box {
    let field = gtk::Box::new(Vertical, 5);
    let caption = label(title, "field-label");
    caption.set_mnemonic_widget(Some(widget));
    field.pack_start(&caption, false, false, 0);
    field.pack_start(widget, false, false, 0);
    if let Some(hint) = hint {
        let hint = label(hint, "field-hint");
        hint.set_line_wrap(true);
        hint.set_ellipsize(pango::EllipsizeMode::None);
        field.pack_start(&hint, false, false, 0);
    }
    field
}
fn button(text: &str, style: &str) -> gtk::Button {
    let widget = gtk::Button::with_label(text);
    class(&widget, style);
    widget
}
fn icon_button(icon: &str, title: &str, style: &str) -> gtk::Button {
    let widget = button("", style);
    widget.set_image(Some(&gtk::Image::from_icon_name(
        Some(icon),
        gtk::IconSize::Menu,
    )));
    widget.set_always_show_image(true);
    widget.set_tooltip_text(Some(title));
    if let Some(accessible) = widget.accessible() {
        gtk::atk::prelude::AtkObjectExt::set_name(&accessible, title);
    }
    widget
}
// Render to a fresh surface: older GTK/Cairo versions can abort when reading
// the cached X11 window surface during a modal dialog's draw cycle.
fn capture_widget(widget: &impl IsA<gtk::Widget>, path: &Path) -> Result<()> {
    // Character animation can queue allocation between a test callback and draw.
    if let Some(container) = widget
        .toplevel()
        .and_then(|widget| widget.downcast::<gtk::Container>().ok())
    {
        container.check_resize();
    }
    let size = widget.allocation();
    let scale = widget.scale_factor().max(1);
    let surface = gtk::cairo::ImageSurface::create(
        gtk::cairo::Format::ARgb32,
        size.width() * scale,
        size.height() * scale,
    )?;
    let context = gtk::cairo::Context::new(&surface)?;
    context.scale(scale as f64, scale as f64);
    widget.draw(&context);
    surface.flush();
    let image =
        gdk::pixbuf_get_from_surface(&surface, 0, 0, size.width() * scale, size.height() * scale)
            .ok_or("Cannot capture widget")?;
    image.savev(path, "png", &[])?;
    Ok(())
}
fn task_context(widget: &impl IsA<gtk::Widget>, menu: &gtk::Menu) -> gtk::EventBox {
    let area = gtk::EventBox::new();
    area.set_visible_window(false);
    area.add(widget);
    area.add_events(gdk::EventMask::BUTTON_RELEASE_MASK);
    let menu = menu.clone();
    area.connect_button_release_event(move |_, event| {
        if event.button() == 3 {
            menu.popup_at_pointer(Some(event));
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    area
}
fn dispose(widget: impl IsA<gtk::Widget>) {
    // GTK3 teardown invalidates widget state. Consume the handle and never query it afterward.
    unsafe {
        widget.destroy();
    }
}
fn clear(container: &gtk::Box) {
    for child in container.children() {
        dispose(child);
    }
}
fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let view = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    view.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    view.add(child);
    view
}
fn text(buffer: &gtk::TextBuffer) -> String {
    buffer
        .text(&buffer.start_iter(), &buffer.end_iter(), true)
        .map(|s| s.to_string())
        .unwrap_or_default()
}
pub fn config_path() -> PathBuf {
    std::env::var_os("FOCUS_ANCHOR_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
                })
                .join("focus-anchor/achor.json")
        })
}
use crate::timer::Timer;
struct Animation {
    sprite: Sprite,
    index: usize,
    last_row: usize,
    last_frame: Instant,
}
// The open inline task card; its fields autosave to the store.
struct CardFields {
    id: i64,
    title: gtk::Entry,
    notes: gtk::TextBuffer,
    status: gtk::Label,
}
// What Undo needs to put a completed task back where it was.
struct Undo {
    id: i64,
    bucket: String,
    position: i64,
    was_active: bool,
    remaining: u64,
    running: bool,
    progress: String,
    deleted: bool,
}
// A task row being dragged; `target` is where it lands on release.
struct RowDrag {
    id: i64,
    start: f64,
    active: bool,
    target: Option<DropAt>,
}
#[derive(Clone, PartialEq, Debug)]
enum DropAt {
    // Into `bucket`, before task `before` (None = at the end).
    Row { bucket: String, before: Option<i64> },
    // Onto a list tab: move to the end of that list.
    Tab(String),
}
pub struct View {
    app: gtk::Application,
    store: RefCell<Store>,
    prefs: RefCell<Value>,
    saved: RefCell<String>,
    pub hud: gtk::ApplicationWindow,
    pub queue: gtk::ApplicationWindow,
    pub pet: gtk::ApplicationWindow,
    title: gtk::Label,
    time: gtk::Label,
    progress: gtk::ProgressBar,
    strip: gtk::Box,
    banner: gtk::Label,
    guard_status: gtk::Label,
    guard_row: gtk::Box,
    back_work: gtk::Button,
    toggle: gtk::Button,
    done: gtk::Button,
    notebook: gtk::Notebook,
    calendar: gtk::Calendar,
    calendar_list: gtk::Box,
    ongoing: gtk::Label,
    mode: gtk::ComboBoxText,
    show_pet: gtk::CheckButton,
    companion: gtk::ScrolledWindow,
    panel: gtk::Box,
    pet_area: gtk::Box,
    pet_dot: gtk::Label,
    pet_time: gtk::Label,
    pet_actions: gtk::Box,
    heading: gtk::Box,
    minimize: gtk::Button,
    minimized: Cell<bool>,
    hidden: Cell<bool>,
    working_markers: RefCell<Vec<glib::WeakRef<gtk::Label>>>,
    activity_motion: Cell<bool>,
    activity_badge: gtk::Label,
    activity_marker: gtk::Label,
    controls_open: Cell<bool>,
    add_task: gtk::Button,
    add_entry: gtk::Entry,
    progress_id: Cell<Option<i64>>,
    date_label: gtk::Label,
    task_preview: gtk::Box,
    list_bar: gtk::Box,
    body_view: gtk::ScrolledWindow,
    // Rows on screen in display order: (task id, bucket, row widget).
    shown: RefCell<Vec<(i64, String, gtk::Widget)>>,
    cursor: Cell<Option<i64>>,
    row_drag: RefCell<Option<RowDrag>>,
    drag_click: Cell<bool>,
    open_card: Cell<Option<i64>>,
    card: RefCell<Option<CardFields>>,
    card_save: RefCell<Option<glib::SourceId>>,
    done_open: Cell<bool>,
    agents_done_open: Cell<bool>,
    peek: RefCell<Option<String>>,
    toast: gtk::Box,
    toast_label: gtk::Label,
    toast_actions: gtk::Box,
    toast_note: gtk::Entry,
    toast_note_button: gtk::Button,
    toast_task: Cell<Option<i64>>,
    toast_timer: RefCell<Option<glib::SourceId>>,
    undo: RefCell<Option<Undo>>,
    task_lists: Vec<gtk::Box>,
    agents_box: gtk::Box,
    filter: gtk::ComboBoxText,
    status_filter: gtk::ComboBoxText,
    search: gtk::SearchEntry,
    image: gtk::Image,
    pet_cards: gtk::Box,
    activity: gtk::Button,
    animation: RefCell<Option<Animation>>,
    pet_motion: RefCell<focus_anchor_core::pet_motion::Animator>,
    sessions: RefCell<Vec<Session>>,
    receiver: RefCell<mpsc::Receiver<Vec<Session>>>,
    stop: Arc<AtomicBool>,
    timer: RefCell<Timer>,
    drag: Cell<Option<(f64, f64, i32, i32)>>,
    dragging: Cell<bool>,
    expanded: Cell<bool>,
    detour_guard: RefCell<focus_anchor_core::DetourGuard>,
    started: Instant,
    overlay: gtk::ApplicationWindow,
    overlay_message: gtk::Label,
    snooze_button: gtk::Button,
    last_housekeeping: Cell<Instant>,
    no_pet: bool,
}
impl View {
    pub fn build(app: &gtk::Application, store: Store, no_pet: bool, smoke: bool) -> Rc<Self> {
        let prefs = fs::read(config_path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({"size":48,"animate":true}));
        let provider = gtk::CssProvider::new();
        if let Err(e) = provider.load_from_data(include_bytes!("style.css")) {
            eprintln!("Theme: {e}");
        }
        if let Some(screen) = gdk::Screen::default() {
            gtk::StyleContext::add_provider_for_screen(
                &screen,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let mode = gtk::ComboBoxText::new();
        mode.append(Some("focus"), "Focus timer");
        mode.append(Some("tasks"), "Task list");
        mode.set_active_id(Some(if store.setting("companion_mode") == "tasks" {
            "tasks"
        } else {
            "focus"
        }));
        // Header: date (drag handle) · Add · Activity · More.
        let heading = gtk::Box::new(Horizontal, 2);
        class(&heading, "anchor-heading");
        let date_label = label(
            &chrono::Local::now().format("%a, %d %b").to_string(),
            "hud-date",
        );
        let header_drag = gtk::EventBox::new();
        header_drag.set_visible_window(false);
        header_drag.set_above_child(true);
        header_drag.set_tooltip_text(Some("Drag to move Anchor"));
        header_drag.add(&date_label);
        header_drag.add_events(
            gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK
                | gdk::EventMask::POINTER_MOTION_MASK,
        );
        heading.pack_start(&header_drag, true, true, 0);
        let add_task = icon_button("list-add-symbolic", "Add task · Ctrl+N", "fa-btn-ghost");
        heading.pack_start(&add_task, false, false, 0);
        let activity_toggle = gtk::ToggleButton::new();
        class(&activity_toggle, "fa-btn-ghost");
        activity_toggle.set_tooltip_text(Some("Activity · Ctrl+2"));
        let activity_content = gtk::Box::new(Horizontal, 6);
        activity_content.pack_start(&gtk::Label::new(Some("Activity")), false, false, 0);
        let activity_badge = gtk::Label::new(None);
        class(&activity_badge, "badge");
        activity_badge.set_valign(gtk::Align::Center);
        activity_badge.set_no_show_all(true);
        activity_content.pack_start(&activity_badge, false, false, 0);
        let activity_marker = label("[>]", "state-marker");
        class(&activity_marker, "status-running");
        activity_marker.set_width_chars(5);
        activity_marker.set_max_width_chars(5);
        activity_marker.set_tooltip_text(Some("Working"));
        activity_marker.set_no_show_all(true);
        activity_content.pack_start(&activity_marker, false, false, 0);
        activity_toggle.add(&activity_content);
        let activity = activity_toggle.upcast::<gtk::Button>();
        heading.pack_start(&activity, false, false, 0);
        let more = gtk::MenuButton::new();
        more.set_label("⋯");
        more.set_tooltip_text(Some("All tasks, Calendar, Settings"));
        class(&more, "fa-btn-ghost");
        heading.pack_start(&more, false, false, 0);
        let minimize = icon_button("go-down-symbolic", "Minimize · Ctrl+M", "fa-btn-ghost");
        heading.pack_start(&minimize, false, false, 0);

        // Focus strip: title · mm:ss · Pause/Resume · Done, then a thin progress bar.
        let strip = gtk::Box::new(Vertical, 0);
        class(&strip, "focus-strip");
        strip.set_no_show_all(true);
        let strip_row = gtk::Box::new(Horizontal, 2);
        class(&strip_row, "strip-row");
        let title = label("", "strip-title");
        title.set_max_width_chars(24);
        let title_open = gtk::Button::new();
        class(&title_open, "task-title-open");
        title_open.set_relief(gtk::ReliefStyle::None);
        title_open.set_tooltip_text(Some("Open this task"));
        title_open.add(&title);
        strip_row.pack_start(&title_open, true, true, 0);
        let time = label("25:00", "hud-timer");
        time.set_ellipsize(pango::EllipsizeMode::None);
        strip_row.pack_start(&time, false, false, 0);
        let toggle = icon_button(
            "media-playback-start-symbolic",
            "Start focus",
            "fa-btn-ghost",
        );
        let done = icon_button("object-select-symbolic", "Done", "fa-btn-ghost");
        strip_row.pack_start(&toggle, false, false, 0);
        strip_row.pack_start(&done, false, false, 0);
        let progress = gtk::ProgressBar::new();
        class(&progress, "focus-progress");
        strip.pack_start(&strip_row, false, false, 0);
        strip.pack_start(&progress, false, false, 0);
        strip_row.show_all();
        progress.show();

        // Guard status appears only while it matters (detour, snooze, unreadable window).
        let guard_row = gtk::Box::new(Horizontal, 8);
        class(&guard_row, "guard-row");
        guard_row.set_no_show_all(true);
        let guard_status = label("Guard paused", "hud-step");
        guard_status.set_tooltip_text(Some("Checks window and tab titles: chat 2 min, distractions 20 sec by default. Configure in Settings."));
        guard_row.pack_start(&guard_status, true, true, 0);
        let back_work = button("Back to work", "fa-btn-ghost");
        back_work.set_tooltip_text(Some("Return to your work window"));
        back_work.set_no_show_all(true);
        guard_row.pack_end(&back_work, false, false, 0);
        guard_status.show();
        let banner = label("", "hud-status-banner");
        banner.set_no_show_all(true);

        // Body: inline add entry, then Tasks or Activity.
        let add_entry = gtk::Entry::new();
        add_entry.set_placeholder_text(Some("New task, Enter to add"));
        class(&add_entry, "add-entry");
        add_entry.set_no_show_all(true);
        let task_preview = gtk::Box::new(Vertical, 0);
        class(&task_preview, "task-body");
        let list_bar = gtk::Box::new(Horizontal, 0);
        class(&list_bar, "list-tabs");
        let pet_cards = gtk::Box::new(Vertical, 0);
        pet_cards.set_no_show_all(true);
        class(&pet_cards, "task-body");
        let body = gtk::Box::new(Vertical, 0);
        body.pack_start(&add_entry, false, false, 0);
        body.pack_start(&task_preview, false, false, 0);
        body.pack_start(&pet_cards, false, false, 0);
        let body_view = scroll(&body);

        // Bottom toast: Done · title · Add note · Undo, or the inline note entry.
        let toast = gtk::Box::new(Horizontal, 2);
        class(&toast, "toast");
        toast.set_no_show_all(true);
        let toast_label = label("", "toast-text");
        toast.pack_start(&toast_label, true, true, 0);
        let toast_actions = gtk::Box::new(Horizontal, 2);
        let add_note = button("Add note", "fa-btn-ghost");
        let undo = button("Undo", "fa-btn-ghost");
        toast_actions.pack_start(&add_note, false, false, 0);
        toast_actions.pack_start(&undo, false, false, 0);
        toast.pack_start(&toast_actions, false, false, 0);
        let toast_note = gtk::Entry::new();
        toast_note.set_placeholder_text(Some("What got done? Enter to save"));
        toast_note.set_no_show_all(true);
        toast.pack_start(&toast_note, true, true, 0);
        toast_label.show();
        toast_actions.show_all();

        let panel = gtk::Box::new(Vertical, 0);
        class(&panel, "companion-panel");
        panel.pack_start(&heading, false, false, 0);
        panel.pack_start(&strip, false, false, 0);
        panel.pack_start(&guard_row, false, false, 0);
        panel.pack_start(&banner, false, false, 0);
        panel.pack_start(&list_bar, false, false, 0);
        panel.pack_start(&body_view, false, false, 0);
        panel.pack_start(&toast, false, false, 0);

        let queue = gtk::ApplicationWindow::new(app);
        queue.set_title("Anchor · Tasks");
        queue.set_default_size(560, 540);
        let queue_shell = gtk::Box::new(Vertical, 8);
        queue.add(&queue_shell);
        let tools = gtk::Box::new(Horizontal, 6);
        tools.set_border_width(10);
        queue_shell.pack_start(&tools, false, false, 0);
        let notebook = gtk::Notebook::new();
        queue_shell.pack_start(&notebook, true, true, 0);
        let ongoing = label("", "hud-step");
        ongoing.set_no_show_all(true);
        let mut task_lists = vec![];
        for name in ["Today", "Inbox", "Done"] {
            let list = gtk::Box::new(Vertical, 6);
            list.set_border_width(12);
            if name == "Today" {
                let page = gtk::Box::new(Vertical, 4);
                ongoing.set_margin_start(14);
                ongoing.set_margin_top(10);
                page.pack_start(&ongoing, false, false, 0);
                page.pack_start(&scroll(&list), true, true, 0);
                notebook.append_page(&page, Some(&gtk::Label::new(Some(name))));
            } else {
                notebook.append_page(&scroll(&list), Some(&gtk::Label::new(Some(name))));
            }
            task_lists.push(list);
        }
        let agents_page = gtk::Box::new(Vertical, 8);
        agents_page.set_border_width(12);
        let filter = gtk::ComboBoxText::new();
        for (id, name) in [
            ("all", "All sources"),
            ("BB", "BB"),
            ("Codex", "Codex"),
            ("Claude", "Claude"),
        ] {
            filter.append(Some(id), name);
        }
        filter.set_active_id(Some("all"));
        let status_filter = gtk::ComboBoxText::new();
        for (id, label) in [
            ("all", "All statuses"),
            ("running", "In progress"),
            ("waiting", "Needs input"),
            ("idle", "Done"),
            ("error", "Failed"),
        ] {
            status_filter.append(Some(id), label);
        }
        status_filter.set_active_id(Some("all"));
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search threads"));
        search.set_hexpand(true);
        let activity_tools = gtk::Box::new(Horizontal, 8);
        activity_tools.pack_start(&search, true, true, 0);
        activity_tools.pack_end(&filter, false, false, 0);
        activity_tools.pack_end(&status_filter, false, false, 0);
        agents_page.pack_start(&activity_tools, false, false, 0);
        let agents_box = gtk::Box::new(Vertical, 0);
        agents_page.pack_start(&scroll(&agents_box), true, true, 0);
        notebook.append_page(&agents_page, Some(&gtk::Label::new(Some("Activity"))));
        let calendar = gtk::Calendar::new();
        let calendar_list = gtk::Box::new(Vertical, 6);
        let calendar_page = gtk::Box::new(Vertical, 8);
        calendar_page.set_border_width(12);
        calendar_page.pack_start(&calendar, false, false, 0);
        calendar_page.pack_start(&scroll(&calendar_list), true, true, 0);
        notebook.append_page(&calendar_page, Some(&gtk::Label::new(Some("Calendar"))));
        let pet = gtk::ApplicationWindow::new(app);
        pet.set_title("achor");
        let hud = pet.clone();
        pet.set_decorated(false);
        pet.set_keep_above(true);
        pet.set_skip_taskbar_hint(true);
        pet.set_skip_pager_hint(true);
        pet.set_type_hint(gdk::WindowTypeHint::Utility);
        pet.set_accept_focus(true);
        pet.set_focus_on_map(false);
        pet.set_resizable(false);
        pet.stick();
        class(&pet, "pet-transparent");
        if let Some(screen) = gtk::prelude::WidgetExt::screen(&pet)
            && let Some(visual) = screen.rgba_visual()
        {
            pet.set_visual(Some(&visual));
        }
        let root = gtk::Box::new(Vertical, 6);
        let companion = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        // Task titles may request extra width; only height should follow the content.
        companion.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        companion.set_size_request(
            prefs["width"].as_i64().unwrap_or(320).clamp(280, 440) as i32,
            -1,
        );
        companion.add(&root);
        pet.add(&companion);

        // Pet mode: the pet, a warning dot, the running time, and four shortcuts.
        let event = gtk::EventBox::new();
        event.set_visible_window(false);
        event.set_above_child(true);
        event.set_tooltip_text(Some("Click for shortcuts · drag to move"));
        event.connect_realize(|event| {
            if let Some(window) = event.window() {
                window.set_cursor(gdk::Cursor::from_name(&window.display(), "grab").as_ref());
            }
        });
        event.add_events(
            gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK
                | gdk::EventMask::POINTER_MOTION_MASK,
        );
        let image = gtk::Image::new();
        image.set_no_show_all(true);
        let pet_overlay = gtk::Overlay::new();
        pet_overlay.add(&image);
        let pet_dot = label("●", "pet-dot");
        pet_dot.set_halign(gtk::Align::End);
        pet_dot.set_valign(gtk::Align::Start);
        pet_dot.set_no_show_all(true);
        pet_overlay.add_overlay(&pet_dot);
        event.add(&pet_overlay);
        let pet_time = label("", "pet-time");
        pet_time.set_halign(gtk::Align::Center);
        pet_time.set_no_show_all(true);
        let pet_actions = gtk::Box::new(Vertical, 6);
        pet_actions.set_no_show_all(true);
        let pet_column = gtk::Box::new(Vertical, 2);
        pet_column.set_halign(gtk::Align::End);
        pet_column.pack_start(&event, false, false, 0);
        pet_column.pack_start(&pet_time, false, false, 0);
        let pet_area = gtk::Box::new(Vertical, 6);
        pet_area.set_halign(gtk::Align::End);
        pet_area.set_no_show_all(true);
        pet_area.pack_start(&pet_column, false, false, 0);
        pet_area.pack_start(&pet_actions, false, false, 0);
        pet_column.show();
        event.show();
        pet_overlay.show();
        root.pack_start(&pet_area, false, false, 0);
        root.pack_start(&panel, false, false, 0);

        let (receiver_tx, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let quit = stop.clone();
        if !smoke {
            thread::spawn(move || {
                let mut collector = sessions::Collector::default();
                while !quit.load(Ordering::Relaxed) {
                    if receiver_tx.send(collector.collect()).is_err() {
                        break;
                    }
                    for _ in 0..20 {
                        if quit.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            });
        }
        let overlay = gtk::ApplicationWindow::new(app);
        overlay.set_title("Return to focus");
        overlay.set_decorated(false);
        overlay.set_keep_above(true);
        overlay.set_skip_taskbar_hint(true);
        overlay.set_transient_for(Some(&pet));
        overlay.set_default_size(420, 170);
        let overlay_box = gtk::Box::new(Vertical, 14);
        overlay_box.set_border_width(20);
        class(&overlay_box, "focus-overlay");
        overlay.add(&overlay_box);
        overlay_box.pack_start(
            &label("Back to your task", "panel-heading"),
            false,
            false,
            0,
        );
        let overlay_message = label("", "hud-step");
        overlay_message.set_line_wrap(true);
        overlay_message.set_max_width_chars(48);
        overlay_box.pack_start(&overlay_message, true, true, 0);
        let overlay_actions = gtk::Box::new(Horizontal, 8);
        let back = button("Back to work", "fa-btn-primary");
        let snooze_button = button("Snooze 2 min", "fa-btn-ghost");
        overlay_actions.pack_start(&back, false, false, 0);
        overlay_actions.pack_start(&snooze_button, false, false, 0);
        overlay_box.pack_end(&overlay_actions, false, false, 0);
        let minutes = store.number("timebox_minutes", 25);
        let activity_motion = store.setting("activity_animation") != "0";
        let show_pet = gtk::CheckButton::with_label("Show pet");
        show_pet.set_tooltip_text(Some(
            "Show only the pet. Click it for shortcuts; Open panel shows tasks.",
        ));
        show_pet.set_active(prefs["showPet"].as_bool().unwrap_or(false));
        let view = Rc::new(Self {
            app: app.clone(),
            store: RefCell::new(store),
            prefs: RefCell::new(prefs),
            saved: RefCell::new(String::new()),
            hud,
            queue,
            pet,
            title,
            time,
            progress,
            strip: strip.clone(),
            banner,
            guard_status,
            guard_row,
            back_work: back_work.clone(),
            toggle,
            done,
            notebook,
            calendar,
            calendar_list,
            ongoing,
            mode: mode.clone(),
            show_pet: show_pet.clone(),
            companion: companion.clone(),
            panel: panel.clone(),
            pet_area,
            pet_dot,
            pet_time,
            pet_actions,
            heading,
            minimize: minimize.clone(),
            minimized: Cell::new(false),
            hidden: Cell::new(false),
            working_markers: RefCell::new(Vec::new()),
            activity_motion: Cell::new(activity_motion),
            activity_badge,
            activity_marker,
            controls_open: Cell::new(false),
            add_task: add_task.clone(),
            add_entry: add_entry.clone(),
            progress_id: Cell::new(None),
            date_label,
            task_preview,
            list_bar,
            body_view,
            shown: RefCell::new(Vec::new()),
            cursor: Cell::new(None),
            row_drag: RefCell::new(None),
            drag_click: Cell::new(false),
            open_card: Cell::new(None),
            card: RefCell::new(None),
            card_save: RefCell::new(None),
            done_open: Cell::new(false),
            agents_done_open: Cell::new(false),
            peek: RefCell::new(None),
            toast,
            toast_label,
            toast_actions,
            toast_note: toast_note.clone(),
            toast_note_button: add_note.clone(),
            toast_task: Cell::new(None),
            toast_timer: RefCell::new(None),
            undo: RefCell::new(None),
            task_lists,
            agents_box,
            filter,
            status_filter,
            search,
            image,
            pet_cards,
            activity,
            animation: RefCell::new(None),
            pet_motion: RefCell::new(focus_anchor_core::pet_motion::Animator::default()),
            sessions: RefCell::new(vec![]),
            receiver: RefCell::new(receiver),
            stop,
            timer: RefCell::new(Timer {
                active: None,
                remaining: minutes * 60,
                running: false,
                last: Instant::now(),
            }),
            drag: Cell::new(None),
            dragging: Cell::new(false),
            expanded: Cell::new(false),
            detour_guard: RefCell::new(focus_anchor_core::DetourGuard::default()),
            started: Instant::now(),
            overlay,
            overlay_message,
            snooze_button,
            last_housekeeping: Cell::new(Instant::now()),
            no_pet,
        });
        let weak = Rc::downgrade(&view);
        title_open.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                let id = v.timer.borrow().active;
                if let Some(id) = id {
                    v.open_card(id);
                }
            }
        });
        let weak = Rc::downgrade(&view);
        back_work.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.return_work();
            }
        });
        let weak = Rc::downgrade(&view);
        show_pet.connect_toggled(move |show| {
            if let Some(v) = weak.upgrade() {
                v.prefs.borrow_mut()["showPet"] = json!(show.is_active());
                if show.is_active() && v.prefs.borrow()["petManifest"].as_str().is_none() {
                    match pets::default_pet() {
                        Ok(pet) => {
                            v.prefs.borrow_mut()["petManifest"] = json!(pet.manifest);
                            v.prefs.borrow_mut()["petMode"] = json!("default");
                        }
                        Err(error) => v.fail(error),
                    }
                }
                if let Err(error) = v
                    .store
                    .borrow()
                    .set("pet_enabled", if show.is_active() { "1" } else { "0" })
                {
                    v.fail(error);
                }
                v.controls_open.set(false);
                v.load_saved_pet();
                v.refresh_pet_cards();
                v.persist();
            }
        });
        let weak = Rc::downgrade(&view);
        mode.connect_changed(move |mode| {
            if let Some(v) = weak.upgrade() {
                let selected = mode.active_id().unwrap_or_else(|| "focus".into());
                if selected == "tasks" {
                    v.timer.borrow_mut().running = false;
                    v.overlay.hide();
                    v.banner.set_text("");
                }
                if let Err(error) = v.store.borrow().set("companion_mode", &selected) {
                    v.fail(error);
                }
                v.refresh();
            }
        });
        macro_rules! action {
            ($text:expr,$tip:expr,$method:ident) => {{
                let b = button($text, "fa-btn");
                b.set_tooltip_text(Some($tip));
                let weak = Rc::downgrade(&view);
                b.connect_clicked(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.$method();
                    }
                });
                b
            }};
        }
        let weak = Rc::downgrade(&view);
        add_task.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.start_adding();
            }
        });
        let weak = Rc::downgrade(&view);
        add_entry.connect_activate(move |_| {
            if let Some(v) = weak.upgrade() {
                v.add_inline();
            }
        });
        let weak = Rc::downgrade(&view);
        add_note.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade()
                && let Some(id) = v.toast_task.get()
            {
                v.toast_add_note(id);
            }
        });
        let weak = Rc::downgrade(&view);
        undo.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.undo_complete();
            }
        });
        let weak = Rc::downgrade(&view);
        toast_note.connect_activate(move |_| {
            if let Some(v) = weak.upgrade() {
                v.save_toast_note();
            }
        });
        let weak = Rc::downgrade(&view);
        minimize.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.set_minimized(!v.minimized.get());
            }
        });
        let weak = Rc::downgrade(&view);
        glib::idle_add_local_once(move || {
            if let Some(v) = weak.upgrade()
                && v.prefs.borrow()["minimized"].as_bool() == Some(true)
            {
                v.set_minimized(true);
            }
        });
        let menu = gtk::Menu::new();
        menu.set_reserve_toggle_size(false);
        for (text, op) in [
            ("All tasks", 10),
            ("Calendar", 8),
            ("Settings", 9),
            ("Interrupt task", 0),
            ("Back to work", 1),
            ("Switch task", 2),
            ("Linked BB threads", 4),
            ("Export Markdown", 11),
            ("Hide Anchor", 12),
        ] {
            if op == 0 {
                let separator = gtk::SeparatorMenuItem::new();
                class(&separator, "focus-only");
                menu.append(&separator);
            }
            let item = gtk::MenuItem::with_label(text);
            if op <= 4 {
                class(&item, "focus-only");
            }
            let weak = Rc::downgrade(&view);
            item.connect_activate(move |_| {
                if let Some(v) = weak.upgrade() {
                    match op {
                        0 => v.interrupt(),
                        1 => v.return_work(),
                        2 => v.rotate(),
                        4 => v.active_links(),
                        10 => v.show_queue(),
                        8 => v.show_calendar(),
                        11 => v.export(),
                        12 => v.hide_panel(),
                        _ => {
                            v.show_queue();
                            v.notebook.set_current_page(Some(5));
                        }
                    }
                }
            });
            menu.append(&item);
        }
        let weak = Rc::downgrade(&view);
        menu.connect_show(move |menu| {
            if let Some(v) = weak.upgrade() {
                for child in menu.children() {
                    if child.style_context().has_class("focus-only") {
                        child.set_visible(v.is_focus_mode());
                    }
                }
            }
        });
        menu.show_all();
        more.set_popup(Some(&menu));
        let heading = label("Tasks", "panel-heading");
        tools.pack_start(&heading, true, true, 0);
        let add = action!("Add task", "Add task", capture);
        add.set_image(Some(&gtk::Image::from_icon_name(
            Some("list-add-symbolic"),
            gtk::IconSize::Menu,
        )));
        add.set_always_show_image(true);
        tools.pack_end(&add, false, false, 0);
        let queue_more = gtk::MenuButton::new();
        queue_more.set_label("⋯");
        class(&queue_more, "fa-btn-ghost");
        let queue_menu = gtk::Menu::new();
        for (name, export) in [("Sort quick wins", false), ("Export Markdown", true)] {
            let item = gtk::MenuItem::with_label(name);
            if !export {
                class(&item, "focus-only");
            }
            let weak = Rc::downgrade(&view);
            item.connect_activate(move |_| {
                if let Some(v) = weak.upgrade() {
                    if export { v.export() } else { v.quick_wins() }
                }
            });
            queue_menu.append(&item);
        }
        let weak = Rc::downgrade(&view);
        queue_menu.connect_show(move |menu| {
            if let Some(v) = weak.upgrade() {
                for child in menu.children() {
                    if child.style_context().has_class("focus-only") {
                        child.set_visible(v.is_focus_mode());
                    }
                }
            }
        });
        queue_menu.show_all();
        queue_more.set_popup(Some(&queue_menu));
        tools.pack_end(&queue_more, false, false, 4);
        let weak = Rc::downgrade(&view);
        view.toggle.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.toggle_timer();
            }
        });
        let weak = Rc::downgrade(&view);
        view.done.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                let id = v.timer.borrow().active;
                if let Some(id) = id {
                    v.complete_task(id);
                }
            }
        });
        let weak = Rc::downgrade(&view);
        view.activity
            .clone()
            .downcast::<gtk::ToggleButton>()
            .unwrap()
            .connect_toggled(move |button| {
                if let Some(v) = weak.upgrade()
                    && button.is_active() != v.expanded.get()
                {
                    v.toggle_activity();
                }
            });
        let weak = Rc::downgrade(&view);
        view.search.connect_search_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.refresh_agents();
            }
        });
        let weak = Rc::downgrade(&view);
        view.status_filter.connect_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.refresh_agents();
            }
        });
        let weak = Rc::downgrade(&view);
        view.filter.connect_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.refresh_agents();
            }
        });
        let weak = Rc::downgrade(&view);
        view.queue.connect_delete_event(move |window, _| {
            window.hide();
            if let Some(v) = weak.upgrade() {
                v.persist();
            }
            glib::Propagation::Stop
        });
        let weak = Rc::downgrade(&view);
        view.hud.connect_delete_event(move |window, _| {
            window.hide();
            if let Some(v) = weak.upgrade() {
                v.persist();
            }
            glib::Propagation::Stop
        });
        for (event, is_pet) in [(&event, true), (&header_drag, false)] {
            let weak = Rc::downgrade(&view);
            event.connect_button_press_event(move |_, e| {
                if let Some(v) = weak.upgrade() {
                    if !is_pet && e.event_type() == gdk::EventType::DoubleButtonPress {
                        v.drag.set(None);
                        v.set_minimized(!v.minimized.get());
                        return glib::Propagation::Stop;
                    }
                    if e.button() == 1 {
                        let (x, y) = e.root();
                        let (wx, wy) = v.pet.position();
                        v.drag.set(Some((x, y, wx, wy)));
                        v.dragging.set(false);
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            let weak = Rc::downgrade(&view);
            event.connect_motion_notify_event(move |_, e| {
                if !e.state().contains(gdk::ModifierType::BUTTON1_MASK) {
                    if let Some(v) = weak.upgrade() {
                        v.drag.set(None);
                        v.dragging.set(false);
                    }
                    return glib::Propagation::Proceed;
                }
                if let Some(v) = weak.upgrade()
                    && let Some((x, y, wx, _)) = v.drag.get()
                {
                    let (nx, ny) = e.root();
                    if !v.dragging.get() && ((nx - x).abs() > 5. || (ny - y).abs() > 5.) {
                        v.dragging.set(true);
                        v.pet
                            .begin_move_drag(1, nx.round() as i32, ny.round() as i32, e.time());
                    }
                    if v.dragging.get() {
                        v.pet_motion.borrow_mut().moving(
                            wx as f64 + (nx - x) - v.pet.position().0 as f64,
                            v.started.elapsed().as_secs_f64(),
                        );
                    }
                }
                glib::Propagation::Proceed
            });
            let weak = Rc::downgrade(&view);
            event.connect_button_release_event(move |_, e| {
                if let Some(v) = weak.upgrade() {
                    if e.button() == 3 {
                        v.pet_menu(e);
                    } else if e.button() == 1 && v.drag.take().is_some() && !v.dragging.get() {
                        if is_pet && v.compact_pet() {
                            v.toggle_pet_controls();
                        } else if is_pet {
                            v.quick_menu(e);
                        }
                    }
                    v.persist();
                }
                glib::Propagation::Stop
            });
        }
        let weak = Rc::downgrade(&view);
        view.pet.connect_configure_event(move |_, event| {
            if let Some(view) = weak.upgrade()
                && let Some((_, _, previous_x, _)) = view.drag.get()
                && view.dragging.get()
            {
                let (x, y) = event.position();
                view.pet_motion.borrow_mut().moving(
                    (x - previous_x) as f64,
                    view.started.elapsed().as_secs_f64(),
                );
                view.drag.set(Some((x as f64, y as f64, x, y)));
                view.persist();
            }
            false
        });
        let weak = Rc::downgrade(&view);
        view.pet.connect_size_allocate(move |window, allocation| {
            if weak.upgrade().is_none() {
                return;
            }
            if let Some(display) = gdk::Display::default()
                && let Some(monitor) = window
                    .window()
                    .and_then(|window| display.monitor_at_window(&window))
                    .or_else(|| display.primary_monitor())
            {
                let area = monitor.workarea();
                let (x, y) = window.position();
                let nx = x.clamp(
                    area.x(),
                    (area.x() + area.width() - allocation.width()).max(area.x()),
                );
                let ny = y.clamp(
                    area.y(),
                    (area.y() + area.height() - allocation.height()).max(area.y()),
                );
                if (nx, ny) != (x, y) {
                    window.move_(nx, ny);
                }
            }
        });
        let weak = Rc::downgrade(&view);
        view.calendar.connect_day_selected(move |_| {
            if let Some(v) = weak.upgrade() {
                v.refresh_calendar();
            }
        });
        let weak = Rc::downgrade(&view);
        view.calendar.connect_month_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.refresh_calendar();
            }
        });
        let weak = Rc::downgrade(&view);
        back.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.return_work();
            }
        });
        let weak = Rc::downgrade(&view);
        view.snooze_button.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.snooze_guard();
            }
        });
        let weak = Rc::downgrade(&view);
        view.overlay.connect_delete_event(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.snooze_guard();
            }
            glib::Propagation::Stop
        });
        for (window, is_queue) in [(&view.pet, false), (&view.queue, true)] {
            let weak = Rc::downgrade(&view);
            window.connect_key_press_event(move |_, event| {
                if let Some(v) = weak.upgrade()
                    && v.navigation_key(event.keyval(), event.state(), is_queue)
                {
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        // Focus moving to something outside the highlighted row (the add entry,
        // a header button) ends the keyboard highlight.
        let weak = Rc::downgrade(&view);
        view.pet.connect_set_focus(move |_, widget| {
            if let Some(v) = weak.upgrade()
                && let Some(widget) = widget
                && let Some(id) = v.cursor.get()
                && !v.row_contains(id, widget)
            {
                v.cursor.set(None);
                v.paint_cursor();
            }
        });
        view.pet
            .add_events(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK);
        // A click that reaches the window was outside the open card: close and save it.
        let weak = Rc::downgrade(&view);
        view.pet.connect_button_press_event(move |_, event| {
            if event.button() == 1
                && let Some(v) = weak.upgrade()
                && v.open_card.get().is_some()
            {
                v.close_card();
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&view);
        view.pet.connect_button_release_event(move |_, event| {
            if event.button() == 3 {
                if let Some(v) = weak.upgrade() {
                    v.quick_menu(event);
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        view.panel.show_all();
        view.settings();
        view.refresh();
        view.pet.show_all();
        if no_pet {
            view.show_queue();
        } else {
            view.queue.hide();
        }
        view.restore_positions();
        view.load_saved_pet();
        view.refresh_pet_cards();
        view.schedule_tick();
        view
    }
    fn fail(&self, error: impl std::fmt::Display) {
        self.banner.set_text(&error.to_string());
    }
    fn change(self: &Rc<Self>, action: impl FnOnce(&mut Store) -> Result<()>) {
        let result = { action(&mut self.store.borrow_mut()) };
        match result {
            Ok(()) => {
                self.banner.set_text("");
                self.refresh();
            }
            Err(e) => self.fail(e),
        }
    }
    pub fn refresh(self: &Rc<Self>) {
        self.progress_id
            .set(self.progress_task().map(|task| task.id));
        let focus = self.is_focus_mode();
        let active = self.store.borrow().active();
        match active {
            Ok(active) => {
                let id = active.as_ref().map(|t| t.id);
                {
                    let mut timer = self.timer.borrow_mut();
                    if timer.active != id {
                        timer.active = id;
                        timer.running = false;
                        timer.remaining = self.store.borrow().number("timebox_minutes", 25) * 60;
                        timer.last = Instant::now();
                    }
                }
                let title = active
                    .as_ref()
                    .map(|t| t.title.clone())
                    .unwrap_or_else(|| "Ready to focus".into());
                self.title.set_text(&title);
                self.title.set_tooltip_text(Some(&title));
                self.strip.set_visible(focus && id.is_some());
                if !focus {
                    self.guard_row.hide();
                }
                self.toggle.set_sensitive(id.is_some());
                self.done.set_sensitive(id.is_some());
            }
            Err(e) => self.fail(e),
        }
        for (index, bucket) in ["today", "inbox", "done"].iter().enumerate() {
            clear(&self.task_lists[index]);
            match self.store.borrow().list(bucket) {
                Ok(tasks) => {
                    let max = self.store.borrow().number("max_active_today", 3) as usize;
                    for (i, task) in tasks.iter().enumerate() {
                        if self.is_focus_mode() && *bucket == "today" && i == max {
                            self.task_lists[index].pack_start(
                                &label("Waiting today", "waiting-divider"),
                                false,
                                false,
                                6,
                            );
                        }
                        self.task_lists[index].pack_start(
                            &self.task_row(task, Some(i), max),
                            false,
                            false,
                            0,
                        );
                    }
                    if tasks.is_empty() {
                        let empty = gtk::Box::new(Vertical, 10);
                        empty.set_border_width(20);
                        empty.pack_start(
                            &label(
                                if index == 2 {
                                    "No completed tasks"
                                } else {
                                    "Your task list is empty"
                                },
                                "section-title",
                            ),
                            false,
                            false,
                            0,
                        );
                        empty.pack_start(
                            &label(
                                if index == 2 {
                                    "Tasks you finish will appear here."
                                } else {
                                    "Add something to work on. Agent threads are in Activity."
                                },
                                "field-hint",
                            ),
                            false,
                            false,
                            0,
                        );
                        if index != 2 {
                            let add =
                                icon_button("list-add-symbolic", "Add a task", "fa-btn-primary");
                            add.set_label("Add task");
                            add.set_halign(gtk::Align::Start);
                            let weak = Rc::downgrade(self);
                            add.connect_clicked(move |_| {
                                if let Some(v) = weak.upgrade() {
                                    v.capture();
                                }
                            });
                            empty.pack_start(&add, false, false, 0);
                        }
                        self.task_lists[index].pack_start(&empty, false, false, 0);
                    }
                }
                Err(e) => self.fail(e),
            }
            self.task_lists[index].show_all();
        }
        self.refresh_task_preview();
        self.refresh_agents();
        self.refresh_calendar();
        self.refresh_pet_cards();
        self.update_timer_label();
        self.sync_companion_layout();
    }
    fn compact_pet(&self) -> bool {
        self.show_pet.is_active() && self.animation.borrow().is_some()
    }
    // Pet mode shows only the pet until a shortcut opens the panel.
    fn sync_companion_layout(&self) {
        let pet = self.compact_pet();
        let open = !pet || self.controls_open.get();
        self.pet_area.set_visible(pet);
        self.image.set_visible(pet);
        self.panel.set_no_show_all(true);
        self.panel.set_visible(open);
        if open {
            self.pet_actions.hide();
        }
        let width = if open {
            self.prefs.borrow()["width"]
                .as_i64()
                .unwrap_or(320)
                .clamp(280, 440) as i32
        } else {
            180
        };
        if self.companion.width_request() != width {
            self.companion.set_size_request(width, -1);
        }
        self.pet.set_visible(!self.no_pet && !self.hidden.get());
        self.pet.resize(1, 1);
    }
    // Clicking the pet closes an open panel, otherwise toggles the four shortcuts.
    fn toggle_pet_controls(self: &Rc<Self>) {
        if self.controls_open.get() {
            self.controls_open.set(false);
            self.sync_companion_layout();
            return;
        }
        if self.pet_actions.get_visible() {
            self.pet_actions.hide();
            self.pet.resize(1, 1);
            return;
        }
        clear(&self.pet_actions);
        let need = self.need_count();
        for (text, action) in [
            ("Add task".to_owned(), 0),
            (
                if self.timer.borrow().running {
                    "Pause focus"
                } else {
                    "Start focus"
                }
                .to_owned(),
                1,
            ),
            (
                if need > 0 {
                    format!("Activity · {need} need you")
                } else {
                    "Activity".into()
                },
                2,
            ),
            ("Open panel".to_owned(), 3),
        ] {
            let shortcut = button(&text, "pet-action");
            shortcut.set_halign(gtk::Align::End);
            let weak = Rc::downgrade(self);
            shortcut.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.pet_action(action);
                }
            });
            self.pet_actions.pack_start(&shortcut, false, false, 0);
            shortcut.show_all();
        }
        self.pet_actions.show();
        self.pet.resize(1, 1);
    }
    fn pet_action(self: &Rc<Self>, action: u8) {
        self.pet_actions.hide();
        if action == 1 {
            self.toggle_timer();
            self.pet.resize(1, 1);
            return;
        }
        self.controls_open.set(true);
        if self.expanded.get() != (action == 2) {
            self.toggle_activity();
        }
        self.sync_companion_layout();
        if action == 0 {
            self.start_adding();
        }
    }
    fn need_count(&self) -> usize {
        self.sessions
            .borrow()
            .iter()
            .filter(|s| matches!(s.status.as_str(), "waiting" | "error"))
            .count()
    }
    fn progress_task(&self) -> Option<Task> {
        let store = self.store.borrow();
        let value = store.setting("task_in_progress");
        let task = value
            .parse::<i64>()
            .ok()
            .and_then(|id| store.get(id).ok().flatten())
            .filter(|task| task.bucket == "today");
        if task.is_none() && !value.is_empty() {
            let _ = store.set("task_in_progress", "");
        }
        task
    }
    fn mark_progress(self: &Rc<Self>, id: Option<i64>) {
        if self.is_focus_mode() {
            return;
        }
        self.change(|store| {
            if let Some(id) = id {
                let task = store.get(id)?.ok_or("Task not found")?;
                if task.bucket == "done" {
                    return Err("Reopen the task before marking it in progress".into());
                }
                if task.bucket != "today" {
                    store.move_bucket(id, "today")?;
                }
                store.set("task_in_progress", &id.to_string())
            } else {
                store.set("task_in_progress", "")
            }
        });
    }
    fn navigation_key(
        self: &Rc<Self>,
        key: gdk::keys::Key,
        modifiers: gdk::ModifierType,
        in_queue: bool,
    ) -> bool {
        use gdk::keys::constants;
        if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
            if key == constants::n || key == constants::N {
                if in_queue {
                    self.capture();
                } else {
                    self.start_adding();
                }
            } else if key == constants::_1 {
                if in_queue {
                    self.show_queue();
                } else if self.expanded.get() {
                    self.toggle_activity();
                }
            } else if key == constants::_2 {
                if in_queue {
                    self.show_queue();
                    self.notebook.set_current_page(Some(3));
                } else {
                    self.toggle_activity();
                }
            } else if (key == constants::m || key == constants::M) && !in_queue {
                self.set_minimized(!self.minimized.get());
            } else if key == constants::_3 {
                self.show_calendar();
            } else if key == constants::comma {
                self.show_queue();
                self.notebook.set_current_page(Some(5));
            } else {
                return false;
            }
            return true;
        }
        if !in_queue
            && !self.expanded.get()
            && !self.minimized.get()
            && !self.compact_pet()
            && self.task_key(key, modifiers)
        {
            return true;
        }
        if key == constants::Escape {
            if in_queue {
                self.queue.hide();
            } else if self.pet_actions.get_visible() {
                self.pet_actions.hide();
                self.pet.resize(1, 1);
            } else if self.toast_note.get_visible() {
                self.hide_toast();
            } else if self.add_entry.get_visible() {
                self.stop_adding();
            } else if self.open_card.get().is_some() {
                self.close_card();
            } else if self.expanded.get() {
                self.toggle_activity();
            } else if self.compact_pet() && self.controls_open.get() {
                self.controls_open.set(false);
                self.sync_companion_layout();
            } else if self.cursor.get().is_some() {
                self.set_cursor(None);
            }
            return true;
        }
        false
    }
    // Task list keys. Alt+Up/Down move the open or highlighted task; while
    // typing in a field, everything else belongs to the field.
    fn task_key(self: &Rc<Self>, key: gdk::keys::Key, modifiers: gdk::ModifierType) -> bool {
        use gdk::keys::constants;
        let up = key == constants::Up || key == constants::KP_Up;
        let down = key == constants::Down || key == constants::KP_Down;
        if modifiers.contains(gdk::ModifierType::MOD1_MASK) {
            if let Some(id) = self.open_card.get().or(self.cursor.get())
                && (up || down)
            {
                self.move_task_by(id, if up { -1 } else { 1 });
                return true;
            }
            return false;
        }
        let focus = self.pet.focused_widget();
        let typing = focus
            .as_ref()
            .is_some_and(|w| w.is::<gtk::Entry>() || w.is::<gtk::TextView>());
        let in_card = self
            .open_card
            .get()
            .zip(focus.as_ref())
            .is_some_and(|(id, w)| self.row_contains(id, w));
        if typing
            || in_card
            || modifiers.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SUPER_MASK)
        {
            return false;
        }
        if up || down {
            self.move_cursor(if up { -1 } else { 1 });
            return true;
        }
        // Row keys act only while focus is on the highlighted row itself.
        let Some(id) = self.cursor.get().filter(|id| {
            self.open_card.get() != Some(*id)
                && self
                    .pet
                    .focused_widget()
                    .is_none_or(|w| self.row_contains(*id, &w))
        }) else {
            return false;
        };
        if key == constants::Return || key == constants::KP_Enter {
            self.open_card(id);
        } else if key == constants::space {
            let next = self.neighbor(id);
            self.complete_task(id);
            self.set_cursor(next);
        } else if key == constants::Delete || key == constants::KP_Delete {
            let next = self.neighbor(id);
            self.delete_task(id);
            self.set_cursor(next);
        } else if key == constants::Menu
            || (key == constants::F10 && modifiers.contains(gdk::ModifierType::SHIFT_MASK))
        {
            if let Some(row) = self.row_widget(id) {
                self.row_menu(id).popup_at_widget(
                    &row,
                    gdk::Gravity::SouthWest,
                    gdk::Gravity::NorthWest,
                    None,
                );
            }
        } else {
            return false;
        }
        true
    }
    fn is_focus_mode(&self) -> bool {
        self.mode.active_id().as_deref() != Some("tasks")
    }
    // Minimized keeps the header and focus strip; the list, Activity, and toast fold away.
    fn set_minimized(self: &Rc<Self>, minimized: bool) {
        if minimized == self.minimized.get() {
            return;
        }
        if minimized {
            self.close_card();
            self.add_entry.set_text("");
            self.add_entry.hide();
            self.hide_toast();
        }
        self.minimized.set(minimized);
        self.body_view.set_visible(!minimized);
        self.list_bar
            .set_visible(!minimized && !self.expanded.get());
        if let Some(image) = self
            .minimize
            .image()
            .and_then(|i| i.downcast::<gtk::Image>().ok())
        {
            image.set_from_icon_name(
                Some(if minimized {
                    "go-up-symbolic"
                } else {
                    "go-down-symbolic"
                }),
                gtk::IconSize::Menu,
            );
        }
        let tip = if minimized {
            "Restore · Ctrl+M"
        } else {
            "Minimize · Ctrl+M"
        };
        self.minimize.set_tooltip_text(Some(tip));
        if let Some(accessible) = self.minimize.accessible() {
            gtk::atk::prelude::AtkObjectExt::set_name(&accessible, tip);
        }
        self.prefs.borrow_mut()["minimized"] = json!(minimized);
        self.pet.resize(1, 1);
    }
    // Hides the window; launching Anchor again (SHOW) brings it back.
    fn hide_panel(&self) {
        self.hidden.set(true);
        self.pet.hide();
    }
    fn start_adding(self: &Rc<Self>) {
        self.set_minimized(false);
        self.close_card();
        if self.expanded.get() {
            self.toggle_activity();
        }
        self.controls_open.set(true);
        self.sync_companion_layout();
        self.add_entry
            .set_placeholder_text(Some(if self.list_view() == "inbox" {
                "New Inbox task, Enter to add"
            } else {
                "New task, Enter to add"
            }));
        self.add_entry.show();
        self.refresh_task_preview();
        self.add_entry.grab_focus();
    }
    fn stop_adding(self: &Rc<Self>) {
        self.add_entry.set_text("");
        self.add_entry.hide();
        self.refresh_task_preview();
    }
    fn add_inline(self: &Rc<Self>) {
        let title = self.add_entry.text().trim().to_owned();
        if title.is_empty() {
            return;
        }
        let bucket = if self.list_view() == "inbox" {
            "inbox"
        } else {
            "today"
        };
        let result = self
            .store
            .borrow_mut()
            .add(&title, "support", bucket, "", "", "", false);
        match result {
            Ok(_) => {
                self.add_entry.set_text("");
                self.banner.set_text("");
                self.refresh();
                self.add_entry.grab_focus();
            }
            Err(error) => self.fail(error),
        }
    }
    fn open_card(self: &Rc<Self>, id: i64) {
        self.set_minimized(false);
        if self.open_card.get() == Some(id) {
            return;
        }
        self.save_card();
        self.card.borrow_mut().take();
        self.add_entry.set_text("");
        self.add_entry.hide();
        self.open_card.set(Some(id));
        if !self.visible_tasks().iter().any(|t| t.id == id)
            && let Some(task) = self.store.borrow().get(id).ok().flatten()
            && task.bucket != "done"
        {
            self.prefs.borrow_mut()["list"] = json!(task.bucket);
        }
        if self.expanded.get() {
            self.expanded.set(false);
            self.refresh_pet_cards();
        }
        self.controls_open.set(true);
        self.sync_companion_layout();
        self.refresh_task_preview();
        if let Some(card) = self.card.borrow().as_ref() {
            card.title.grab_focus();
            card.title.set_position(-1);
        }
    }
    // Write the open card to the store; an empty title keeps the stored one.
    fn save_card(&self) {
        if let Some(source) = self.card_save.borrow_mut().take() {
            source.remove();
        }
        let Some((id, title, notes, status)) = self.card.borrow().as_ref().map(|card| {
            (
                card.id,
                card.title.text().trim().to_owned(),
                text(&card.notes).trim().to_owned(),
                card.status.clone(),
            )
        }) else {
            return;
        };
        let Some(task) = self.store.borrow().get(id).ok().flatten() else {
            return;
        };
        if title.is_empty() {
            status.set_text("Title needed");
            return;
        }
        if task.title == title && task.description == notes {
            status.set_text("Saved");
            return;
        }
        let result = self.store.borrow().edit(
            id,
            &title,
            &task.kind,
            &task.next_step,
            &notes,
            &task.due_time,
        );
        match result {
            Ok(()) => {
                status.set_text("Saved");
                if self.timer.borrow().active == Some(id) {
                    self.title.set_text(&title);
                }
            }
            Err(error) => {
                status.set_text("Not saved");
                self.fail(error);
            }
        }
    }
    fn schedule_card_save(self: &Rc<Self>) {
        if let Some(card) = self.card.borrow().as_ref() {
            card.status.set_text("Saving…");
        }
        self.fit_body();
        if let Some(source) = self.card_save.borrow_mut().take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(Duration::from_millis(400), move || {
            if let Some(v) = weak.upgrade() {
                v.card_save.borrow_mut().take();
                v.save_card();
            }
        });
        *self.card_save.borrow_mut() = Some(source);
    }
    fn close_card(self: &Rc<Self>) {
        if self.open_card.get().is_none() {
            return;
        }
        self.save_card();
        self.open_card.set(None);
        self.card.borrow_mut().take();
        self.refresh();
    }
    fn focus_on(self: &Rc<Self>, id: i64) {
        self.save_card();
        self.open_card.set(None);
        self.card.borrow_mut().take();
        if self.is_focus_mode() {
            self.change(|s| s.focus(id));
            let mut timer = self.timer.borrow_mut();
            timer.running = true;
            timer.last = Instant::now();
            drop(timer);
            self.update_timer_label();
        } else {
            self.mark_progress(Some(id));
        }
    }
    // The selected list: "today", "inbox", or "all".
    fn list_view(&self) -> String {
        match self.prefs.borrow()["list"].as_str() {
            Some(name @ ("inbox" | "all")) => name.to_owned(),
            _ => "today".to_owned(),
        }
    }
    fn set_list_view(self: &Rc<Self>, name: &str) {
        if self.list_view() == name {
            return;
        }
        self.prefs.borrow_mut()["list"] = json!(name);
        self.persist();
        self.refresh_task_preview();
    }
    // Open tasks of the selected list in display order, with their bucket.
    fn visible_tasks(&self) -> Vec<Task> {
        let store = self.store.borrow();
        match self.list_view().as_str() {
            "all" => {
                let mut tasks = store.list("today").unwrap_or_default();
                tasks.extend(store.list("inbox").unwrap_or_default());
                tasks
            }
            name => store.list(name).unwrap_or_default(),
        }
    }
    // List switcher: Today N · Inbox N · All. Rows can be dropped on a tab.
    fn refresh_list_bar(self: &Rc<Self>) {
        clear(&self.list_bar);
        let view = self.list_view();
        let count = |bucket| self.store.borrow().list(bucket).map_or(0, |t| t.len());
        for (name, text) in [
            ("today", format!("Today {}", count("today"))),
            ("inbox", format!("Inbox {}", count("inbox"))),
            ("all", "All".to_owned()),
        ] {
            let tab = button(&text, "list-tab");
            tab.set_widget_name(&format!("tab-{name}"));
            tab.set_tooltip_text(Some(match name {
                "today" => "Today's tasks",
                "inbox" => "Inbox: later, not planned for today",
                _ => "Today, then Inbox",
            }));
            if name == view {
                class(&tab, "active");
            }
            let weak = Rc::downgrade(self);
            tab.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.set_list_view(name);
                }
            });
            self.list_bar.pack_start(&tab, false, false, 0);
        }
        self.list_bar.show_all();
    }
    // Tasks body: list switcher, rows or the open card, then "Done today".
    fn refresh_task_preview(self: &Rc<Self>) {
        self.save_card();
        self.card.borrow_mut().take();
        self.row_drag.borrow_mut().take();
        self.shown.borrow_mut().clear();
        clear(&self.task_preview);
        let expanded = self.expanded.get();
        self.task_preview.set_visible(!expanded);
        self.list_bar
            .set_visible(!expanded && !self.minimized.get());
        if expanded {
            self.fit_body();
            return;
        }
        self.refresh_list_bar();
        let view = self.list_view();
        let tasks = self.visible_tasks();
        let visible = |id: Option<i64>| id.filter(|id| tasks.iter().any(|t| t.id == *id));
        self.open_card.set(visible(self.open_card.get()));
        self.cursor.set(visible(self.cursor.get()));
        let now = if self.is_focus_mode() {
            self.timer.borrow().active
        } else {
            self.progress_id.get()
        };
        if tasks.is_empty() && !self.add_entry.get_visible() {
            let empty = gtk::Box::new(Horizontal, 4);
            class(&empty, "empty-line");
            let text = match view.as_str() {
                "inbox" => "Inbox is empty.",
                "all" => "No open tasks.",
                _ => "Nothing planned.",
            };
            empty.pack_start(&label(text, "hint"), false, false, 0);
            let add = button("Add a task", "link");
            let weak = Rc::downgrade(self);
            add.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.start_adding();
                }
            });
            empty.pack_start(&add, false, false, 0);
            self.task_preview.pack_start(&empty, false, false, 0);
        }
        let mut group = "";
        for task in &tasks {
            if view == "all" && group != task.bucket {
                group = if task.bucket == "today" {
                    "today"
                } else {
                    "inbox"
                };
                let name = if group == "today" { "Today" } else { "Inbox" };
                self.task_preview
                    .pack_start(&label(name, "group-label"), false, false, 0);
            }
            let (row, target) = if self.open_card.get() == Some(task.id) {
                let card = self.task_card(task, now == Some(task.id));
                (card.clone(), card)
            } else {
                self.task_line(task, now == Some(task.id))
            };
            self.shown
                .borrow_mut()
                .push((task.id, task.bucket.clone(), target));
            self.task_preview.pack_start(&row, false, false, 0);
        }
        if view == "inbox" {
            for child in self.task_preview.children() {
                child.show_all();
            }
            self.after_rows();
            return;
        }
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let done = self
            .store
            .borrow()
            .list("done")
            .unwrap_or_default()
            .into_iter()
            .filter(|t| {
                t.completed_at
                    .as_deref()
                    .is_some_and(|d| d.starts_with(&today))
            })
            .collect::<Vec<_>>();
        if !done.is_empty() {
            let open = self.done_open.get();
            let group = button(
                &format!(
                    "{} Done today · {}",
                    if open { "▾" } else { "▸" },
                    done.len()
                ),
                "group-toggle",
            );
            group.set_halign(gtk::Align::Start);
            let weak = Rc::downgrade(self);
            group.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.done_open.set(!v.done_open.get());
                    v.refresh_task_preview();
                }
            });
            self.task_preview.pack_start(&group, false, false, 0);
            if open {
                for task in &done {
                    self.task_preview
                        .pack_start(&self.done_line(task), false, false, 0);
                }
            }
        }
        for child in self.task_preview.children() {
            child.show_all();
        }
        self.after_rows();
    }
    // Size the body, restore keyboard focus lost to the rebuild, and keep the
    // open card or cursor row in view.
    fn after_rows(self: &Rc<Self>) {
        self.fit_body();
        let id = self.open_card.get().or(self.cursor.get());
        if self.open_card.get().is_none()
            && self.pet.focused_widget().is_none()
            && let Some(id) = self.cursor.get()
        {
            self.focus_row(id);
        }
        self.paint_cursor();
        if let Some(id) = id {
            let weak = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                if let Some(v) = weak.upgrade() {
                    v.reveal(id);
                }
            });
        }
    }
    fn row_widget(&self, id: i64) -> Option<gtk::Widget> {
        self.shown
            .borrow()
            .iter()
            .find(|(row, _, _)| *row == id)
            .map(|(_, _, widget)| widget.clone())
    }
    // Scroll the body so a row (or the open card) is fully visible.
    fn reveal(&self, id: i64) {
        let Some(widget) = self.row_widget(id) else {
            return;
        };
        if let Some(body) = self.task_preview.parent()
            && let Some((_, y)) = widget.translate_coordinates(&body, 0, 0)
        {
            let height = widget.allocated_height();
            self.body_view
                .vadjustment()
                .clamp_page(f64::from(y), f64::from(y + height));
        }
    }
    fn paint_cursor(&self) {
        let cursor = self.cursor.get();
        for (id, _, widget) in self.shown.borrow().iter() {
            let style = widget.style_context();
            if cursor == Some(*id) {
                style.add_class("cursor");
            } else {
                style.remove_class("cursor");
            }
        }
    }
    // Give keyboard focus to a row's title so Tab and screen readers follow the cursor.
    fn focus_row(&self, id: i64) {
        if let Some(open) = self.row_title(id) {
            open.grab_focus();
        }
    }
    fn row_contains(&self, id: i64, widget: &gtk::Widget) -> bool {
        self.row_widget(id)
            .is_some_and(|row| *widget == row || widget.is_ancestor(&row))
    }
    fn row_title(&self, id: i64) -> Option<gtk::Widget> {
        self.row_widget(id)?
            .downcast::<gtk::Container>()
            .ok()?
            .children()
            .into_iter()
            .find(|w| w.style_context().has_class("task-title-open"))
    }
    fn set_cursor(&self, id: Option<i64>) {
        self.cursor.set(id);
        self.paint_cursor();
        if let Some(id) = id {
            self.focus_row(id);
            self.reveal(id);
        }
    }
    fn move_cursor(&self, step: i32) {
        let ids = self
            .shown
            .borrow()
            .iter()
            .map(|(id, _, _)| *id)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return;
        }
        let next = match self
            .cursor
            .get()
            .or(self.open_card.get())
            .and_then(|id| ids.iter().position(|n| *n == id))
        {
            Some(index) => (index as i64 + i64::from(step)).clamp(0, ids.len() as i64 - 1) as usize,
            None if step > 0 => 0,
            None => ids.len() - 1,
        };
        self.set_cursor(Some(ids[next]));
    }
    // The row after `id` (or before it, at the end): where the cursor goes when `id` leaves.
    fn neighbor(&self, id: i64) -> Option<i64> {
        let shown = self.shown.borrow();
        let index = shown.iter().position(|(row, _, _)| *row == id)?;
        shown
            .get(index + 1)
            .or_else(|| index.checked_sub(1).and_then(|i| shown.get(i)))
            .map(|(row, _, _)| *row)
    }
    // Reorder: put `id` into `bucket` before task `before` (None = at the end).
    // Drag and drop, Alt+Up/Down, and the row menu all go through here.
    fn drop_task(self: &Rc<Self>, id: i64, bucket: &str, before: Option<i64>) {
        if before == Some(id) {
            return;
        }
        let bucket = bucket.to_owned();
        self.change(move |store| {
            let task = store.get(id)?.ok_or("Task not found")?;
            let mut ids = store
                .list(&bucket)?
                .into_iter()
                .map(|t| t.id)
                .filter(|t| *t != id)
                .collect::<Vec<_>>();
            if task.bucket != bucket {
                store.move_bucket(id, &bucket)?;
            }
            let at = before
                .and_then(|b| ids.iter().position(|t| *t == b))
                .unwrap_or(ids.len());
            ids.insert(at, id);
            store.reorder(&ids)
        });
    }
    fn move_task_by(self: &Rc<Self>, id: i64, step: i32) {
        let Some(task) = self.store.borrow().get(id).ok().flatten() else {
            return;
        };
        let ids = self
            .store
            .borrow()
            .list(&task.bucket)
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.id)
            .collect::<Vec<_>>();
        let Some(index) = ids.iter().position(|t| *t == id) else {
            return;
        };
        let before = if step < 0 {
            match index.checked_sub(1) {
                Some(i) => Some(ids[i]),
                None => return,
            }
        } else if index + 1 < ids.len() {
            ids.get(index + 2).copied()
        } else {
            return;
        };
        self.drop_task(id, &task.bucket, before);
        if let Some(card) = self.card.borrow().as_ref() {
            card.title.grab_focus();
            card.title.set_position(-1);
        } else {
            self.set_cursor(Some(id));
        }
    }
    fn begin_row_drag(&self, id: i64, start: f64) {
        *self.row_drag.borrow_mut() = Some(RowDrag {
            id,
            start,
            active: false,
            target: None,
        });
    }
    // Pointer at (x, y) in panel coordinates: mark the drop line or list tab.
    fn drag_over(&self, x: i32, y: i32) {
        let Some(id) = self.row_drag.borrow_mut().as_mut().map(|drag| {
            drag.active = true;
            drag.id
        }) else {
            return;
        };
        let within = |widget: &gtk::Widget| {
            widget
                .translate_coordinates(&self.panel, 0, 0)
                .map(|(wx, wy)| {
                    (
                        wx,
                        wy,
                        wx + widget.allocated_width(),
                        wy + widget.allocated_height(),
                    )
                })
        };
        for (row, _, widget) in self.shown.borrow().iter() {
            let style = widget.style_context();
            style.remove_class("drop-before");
            style.remove_class("drop-after");
            if *row == id {
                style.add_class("dragging");
            }
        }
        let mut target = None;
        for tab in self.list_bar.children() {
            tab.style_context().remove_class("drop-target");
            let name = tab.widget_name();
            let Some(bucket) = name.strip_prefix("tab-").filter(|b| *b != "all") else {
                continue;
            };
            if target.is_none()
                && within(&tab).is_some_and(|(l, t, r, b)| x >= l && x < r && y >= t && y < b)
            {
                class(&tab, "drop-target");
                target = Some(DropAt::Tab(bucket.to_owned()));
            }
        }
        if target.is_none() {
            let shown = self.shown.borrow();
            let mut previous: Option<&(i64, String, gtk::Widget)> = None;
            for entry in shown.iter() {
                let Some((_, top, _, bottom)) = within(&entry.2) else {
                    continue;
                };
                if y < (top + bottom) / 2 {
                    // Above the first row of a new group: end of the previous group.
                    let gap = previous.filter(|p| p.1 != entry.1 && y < top);
                    target = Some(match gap {
                        Some(p) => {
                            class(&p.2, "drop-after");
                            DropAt::Row {
                                bucket: p.1.clone(),
                                before: None,
                            }
                        }
                        None => {
                            class(&entry.2, "drop-before");
                            DropAt::Row {
                                bucket: entry.1.clone(),
                                before: Some(entry.0),
                            }
                        }
                    });
                    break;
                }
                previous = Some(entry);
            }
            if target.is_none()
                && let Some(last) = previous
            {
                class(&last.2, "drop-after");
                target = Some(DropAt::Row {
                    bucket: last.1.clone(),
                    before: None,
                });
            }
            // Dropping a row just above or below itself changes nothing: hide the line.
            if let Some(DropAt::Row { bucket, before }) = &target {
                let ids = shown
                    .iter()
                    .filter(|e| &e.1 == bucket)
                    .map(|e| e.0)
                    .collect::<Vec<_>>();
                let at = before
                    .and_then(|b| ids.iter().position(|t| *t == b))
                    .unwrap_or(ids.len());
                if ids
                    .iter()
                    .position(|t| *t == id)
                    .is_some_and(|index| at == index || at == index + 1)
                {
                    for entry in shown.iter() {
                        entry.2.style_context().remove_class("drop-before");
                        entry.2.style_context().remove_class("drop-after");
                    }
                    target = None;
                }
            }
        }
        if let Some(drag) = self.row_drag.borrow_mut().as_mut() {
            drag.target = target;
        }
    }
    // Release: apply the drop, if any, and clear the indicator.
    fn drop_dragged(self: &Rc<Self>) {
        let Some(drag) = self.row_drag.borrow_mut().take() else {
            return;
        };
        match drag.target {
            Some(DropAt::Row { bucket, before }) => self.drop_task(drag.id, &bucket, before),
            Some(DropAt::Tab(bucket)) => {
                let moved = self
                    .store
                    .borrow()
                    .get(drag.id)
                    .ok()
                    .flatten()
                    .is_some_and(|t| t.bucket != bucket);
                if moved {
                    self.drop_task(drag.id, &bucket, None);
                    let name = if bucket == "today" { "Today" } else { "Inbox" };
                    self.show_toast(&format!("Moved to {name}"), false, 2);
                } else {
                    self.refresh_task_preview();
                }
            }
            None => self.refresh_task_preview(),
        }
    }
    // The window takes its minimum size, so give the body its natural height (capped).
    fn fit_body(&self) {
        let natural = self
            .body_view
            .child()
            .map_or(0, |body| body.preferred_height().1);
        self.body_view.set_min_content_height(natural.min(420));
        self.pet.resize(1, 1);
    }
    // One task row: (widget to pack, the row itself). The title opens the card
    // on click and reorders on drag; right-click opens the row menu.
    fn task_line(self: &Rc<Self>, task: &Task, now: bool) -> (gtk::Widget, gtk::Widget) {
        let row = gtk::Box::new(Horizontal, 8);
        class(&row, "task-line");
        let id = task.id;
        let check = gtk::CheckButton::new();
        check.set_tooltip_text(Some("Mark done · Space"));
        if let Some(accessible) = check.accessible() {
            gtk::atk::prelude::AtkObjectExt::set_name(
                &accessible,
                &format!("Done: {}", task.title),
            );
        }
        let weak = Rc::downgrade(self);
        check.connect_toggled(move |check| {
            if check.is_active()
                && let Some(v) = weak.upgrade()
            {
                v.complete_task(id);
            }
        });
        row.pack_start(&check, false, false, 0);
        let title = label(&task.title, "task-title");
        let open = gtk::Button::new();
        class(&open, "task-title-open");
        open.set_relief(gtk::ReliefStyle::None);
        open.add(&title);
        // Full title as a tooltip only when it is cut off.
        open.set_has_tooltip(true);
        let full = task.title.clone();
        open.connect_query_tooltip(move |open, _, _, _, tooltip| {
            let cut = open
                .child()
                .and_then(|child| child.downcast::<gtk::Label>().ok())
                .and_then(|label| label.layout())
                .is_some_and(|layout| layout.is_ellipsized());
            if cut {
                tooltip.set_text(Some(&full));
            }
            cut
        });
        open.add_events(gdk::EventMask::BUTTON1_MOTION_MASK);
        let weak = Rc::downgrade(self);
        open.connect_button_press_event(move |_, event| {
            if event.button() == 1
                && event.event_type() == gdk::EventType::ButtonPress
                && let Some(v) = weak.upgrade()
            {
                v.begin_row_drag(id, event.root().1);
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        open.connect_motion_notify_event(move |open, event| {
            let Some(v) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let pending = v
                .row_drag
                .borrow()
                .as_ref()
                .map(|drag| drag.active || (event.root().1 - drag.start).abs() > 6.);
            if pending != Some(true) || !event.state().contains(gdk::ModifierType::BUTTON1_MASK) {
                return glib::Propagation::Proceed;
            }
            let (x, y) = event.position();
            let (x, y) = (x as i32, y as i32);
            if let Some((px, py)) = open.translate_coordinates(&v.panel, x, y) {
                v.drag_over(px, py);
            }
            // Near the top or bottom edge of a long list: scroll.
            if let Some((_, vy)) = open.translate_coordinates(&v.body_view, x, y) {
                let height = v.body_view.allocated_height();
                let step = if vy < 24 {
                    -12.
                } else if vy > height - 24 {
                    12.
                } else {
                    0.
                };
                if step != 0. {
                    let adjustment = v.body_view.vadjustment();
                    adjustment.set_value(adjustment.value() + step);
                }
            }
            glib::Propagation::Stop
        });
        let weak = Rc::downgrade(self);
        open.connect_button_release_event(move |_, event| {
            if event.button() == 1
                && let Some(v) = weak.upgrade()
            {
                let active = v.row_drag.borrow().as_ref().is_some_and(|d| d.active);
                if active {
                    // The button may still emit "clicked"; drop after it, and ignore that click.
                    v.drag_click.set(true);
                    let weak = Rc::downgrade(&v);
                    glib::idle_add_local_once(move || {
                        if let Some(v) = weak.upgrade() {
                            v.drag_click.set(false);
                            v.drop_dragged();
                        }
                    });
                } else {
                    v.row_drag.borrow_mut().take();
                }
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        open.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade()
                && !v.drag_click.replace(false)
            {
                v.open_card(id);
            }
        });
        let weak = Rc::downgrade(self);
        open.connect_focus_in_event(move |_, _| {
            if let Some(v) = weak.upgrade()
                && v.pet.gets_focus_visible()
                && v.cursor.get() != Some(id)
            {
                v.cursor.set(Some(id));
                v.paint_cursor();
            }
            glib::Propagation::Proceed
        });
        row.pack_start(&open, true, true, 0);
        if let Ok(items) = self.store.borrow().subtasks(id)
            && !items.is_empty()
        {
            let done = items.iter().filter(|item| item.done).count();
            row.pack_start(
                &hint(&format!("{done}/{}", items.len()), "hint"),
                false,
                false,
                0,
            );
        }
        if now {
            row.pack_start(&hint("now", "hint-now"), false, false, 0);
        }
        let area = gtk::EventBox::new();
        area.set_visible_window(false);
        area.add(&row);
        area.add_events(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK);
        let weak = Rc::downgrade(self);
        area.connect_button_press_event(move |_, event| {
            if event.button() != 3 {
                return glib::Propagation::Proceed;
            }
            if let Some(v) = weak.upgrade() {
                v.row_menu(id).popup_at_pointer(Some(event));
            }
            glib::Propagation::Stop
        });
        // Keep the release from reaching the window, which opens the panel menu.
        area.connect_button_release_event(|_, event| {
            if event.button() == 3 {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        (area.upcast(), row.upcast())
    }
    // Right-click menu for a task row: move, schedule, focus, delete (with Undo).
    fn row_menu(self: &Rc<Self>, id: i64) -> gtk::Menu {
        let menu = gtk::Menu::new();
        menu.set_reserve_toggle_size(false);
        let bucket = self
            .store
            .borrow()
            .get(id)
            .ok()
            .flatten()
            .map(|t| t.bucket)
            .unwrap_or_default();
        let target = if bucket == "today" { "inbox" } else { "today" };
        let items = [
            (
                if target == "today" {
                    "Move to Today"
                } else {
                    "Move to Inbox"
                },
                0,
            ),
            ("Schedule…", 1),
            ("Focus on this", 2),
            ("", 4),
            ("Delete", 3),
        ];
        for (title, action) in items {
            if title.is_empty() {
                menu.append(&gtk::SeparatorMenuItem::new());
                continue;
            }
            let item = gtk::MenuItem::with_label(title);
            let weak = Rc::downgrade(self);
            item.connect_activate(move |_| {
                if let Some(v) = weak.upgrade() {
                    match action {
                        0 => v.drop_task(id, target, None),
                        1 => {
                            v.close_card();
                            v.edit_task(Some(id), false);
                        }
                        2 => v.focus_on(id),
                        _ => v.delete_task(id),
                    }
                }
            });
            menu.append(&item);
        }
        menu.show_all();
        menu
    }
    // Inline editor: title, notes, subtasks, Focus on this. Changes autosave.
    fn task_card(self: &Rc<Self>, task: &Task, now: bool) -> gtk::Widget {
        let id = task.id;
        let root = gtk::EventBox::new();
        root.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
        // Clicks inside the card must not reach the window, which closes the card.
        root.connect_button_press_event(|_, _| glib::Propagation::Stop);
        let card = gtk::Box::new(Vertical, 4);
        class(&card, "task-card");
        root.add(&card);
        let top = gtk::Box::new(Horizontal, 8);
        let check = gtk::CheckButton::new();
        check.set_tooltip_text(Some("Mark done"));
        let weak = Rc::downgrade(self);
        check.connect_toggled(move |check| {
            if check.is_active()
                && let Some(v) = weak.upgrade()
            {
                v.complete_task(id);
            }
        });
        top.pack_start(&check, false, false, 0);
        let title = gtk::Entry::new();
        title.set_text(&task.title);
        class(&title, "card-title");
        title.set_tooltip_text(Some("Title · Enter or Esc to close"));
        let weak = Rc::downgrade(self);
        title.connect_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.schedule_card_save();
            }
        });
        let weak = Rc::downgrade(self);
        title.connect_activate(move |_| {
            if let Some(v) = weak.upgrade() {
                v.close_card();
            }
        });
        top.pack_start(&title, true, true, 0);
        card.pack_start(&top, false, false, 0);
        let buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
        buffer.set_text(&task.description);
        let notes = gtk::TextView::with_buffer(&buffer);
        class(&notes, "card-notes");
        notes.set_wrap_mode(gtk::WrapMode::WordChar);
        notes.set_top_margin(6);
        notes.set_bottom_margin(6);
        notes.set_left_margin(8);
        notes.set_right_margin(8);
        notes.set_size_request(-1, 52);
        notes.set_tooltip_text(Some("Notes"));
        let weak = Rc::downgrade(self);
        buffer.connect_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.schedule_card_save();
            }
        });
        notes.set_margin_start(24);
        card.pack_start(&notes, false, false, 0);
        let subs = gtk::Box::new(Vertical, 0);
        let fill: Rc<dyn Fn()> = {
            let weak = Rc::downgrade(self);
            let subs = subs.clone();
            Rc::new(move || {
                clear(&subs);
                if let Some(v) = weak.upgrade()
                    && let Ok(items) = v.store.borrow().subtasks(id)
                {
                    for item in items {
                        let check = gtk::CheckButton::with_label(&item.title);
                        class(&check, "card-sub");
                        check.set_active(item.done);
                        let weak = Rc::downgrade(&v);
                        check.connect_toggled(move |_| {
                            if let Some(v) = weak.upgrade()
                                && let Err(error) = v.store.borrow().toggle_subtask(item.id)
                            {
                                v.fail(error);
                            }
                        });
                        subs.pack_start(&check, false, false, 0);
                    }
                }
                subs.show_all();
            })
        };
        fill();
        card.pack_start(&subs, false, false, 0);
        let add_sub = gtk::Entry::new();
        class(&add_sub, "card-sub-entry");
        add_sub.set_placeholder_text(Some("+ Subtask"));
        add_sub.set_tooltip_text(Some("Add subtask · Enter"));
        let weak = Rc::downgrade(self);
        add_sub.connect_activate(move |entry| {
            let title = entry.text().trim().to_owned();
            if title.is_empty() {
                return;
            }
            if let Some(v) = weak.upgrade() {
                let result = v.store.borrow().add_subtask(id, &title);
                match result {
                    Ok(()) => {
                        entry.set_text("");
                        fill();
                        v.fit_body();
                        entry.grab_focus();
                    }
                    Err(error) => v.fail(error),
                }
            }
        });
        card.pack_start(&add_sub, false, false, 0);
        let footer = gtk::Box::new(Horizontal, 8);
        if now {
            footer.pack_start(&hint("In focus now", "hint-now"), false, false, 0);
        } else {
            let focus = button("Focus on this", "link");
            let weak = Rc::downgrade(self);
            focus.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.focus_on(id);
                }
            });
            footer.pack_start(&focus, false, false, 0);
        }
        let more = button("More details…", "link");
        more.set_tooltip_text(Some("Schedule, due time, images, and links"));
        let weak = Rc::downgrade(self);
        more.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.close_card();
                v.edit_task(Some(id), false);
            }
        });
        footer.pack_start(&more, false, false, 0);
        let status = hint("Saved", "hint");
        footer.pack_end(&status, false, false, 0);
        footer.set_margin_start(24);
        card.pack_start(&footer, false, false, 0);
        *self.card.borrow_mut() = Some(CardFields {
            id,
            title,
            notes: buffer,
            status,
        });
        root.upcast()
    }
    fn done_line(self: &Rc<Self>, task: &Task) -> gtk::Widget {
        let row = gtk::Box::new(Horizontal, 8);
        class(&row, "task-line");
        let id = task.id;
        let check = gtk::CheckButton::new();
        check.set_active(true);
        check.set_tooltip_text(Some("Mark not done"));
        let weak = Rc::downgrade(self);
        check.connect_toggled(move |check| {
            if !check.is_active()
                && let Some(v) = weak.upgrade()
            {
                v.change(|s| s.move_bucket(id, "today"));
            }
        });
        row.pack_start(&check, false, false, 0);
        let body = gtk::Box::new(Vertical, 0);
        let title = label("", "done-title");
        title.set_markup(&format!("<s>{}</s>", glib::markup_escape_text(&task.title)));
        body.pack_start(&title, false, false, 0);
        let note = done_note(task);
        if note.is_empty() {
            body.pack_start(&label("Add note", "link-hint"), false, false, 0);
        } else {
            let note = label(note, "done-note");
            note.set_tooltip_text(Some(note.text().as_str()));
            body.pack_start(&note, false, false, 0);
        }
        let open = gtk::Button::new();
        class(&open, "task-title-open");
        open.set_relief(gtk::ReliefStyle::None);
        open.set_tooltip_text(Some(if note.is_empty() {
            "Add a note"
        } else {
            "Edit note"
        }));
        open.add(&body);
        let weak = Rc::downgrade(self);
        open.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.toast_add_note(id);
            }
        });
        row.pack_start(&open, true, true, 0);
        row.upcast()
    }
    fn cancel_toast_timer(&self) {
        if let Some(source) = self.toast_timer.borrow_mut().take() {
            source.remove();
        }
    }
    fn show_toast(self: &Rc<Self>, text: &str, actions: bool, seconds: u64) {
        self.cancel_toast_timer();
        self.toast_label.set_text(text);
        self.toast_label.set_tooltip_text(Some(text));
        self.toast_label.show();
        self.toast_actions.set_visible(actions);
        self.toast_note.hide();
        self.toast.show();
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(Duration::from_secs(seconds), move || {
            if let Some(v) = weak.upgrade() {
                v.toast_timer.borrow_mut().take();
                v.hide_toast();
            }
        });
        *self.toast_timer.borrow_mut() = Some(source);
        self.pet.resize(1, 1);
    }
    fn hide_toast(&self) {
        self.cancel_toast_timer();
        self.toast_note.hide();
        self.toast.hide();
        self.pet.resize(1, 1);
    }
    fn toast_add_note(self: &Rc<Self>, id: i64) {
        self.cancel_toast_timer();
        self.toast_task.set(Some(id));
        let note = self
            .store
            .borrow()
            .get(id)
            .ok()
            .flatten()
            .map(|task| done_note(&task).to_owned())
            .unwrap_or_default();
        self.toast_label.hide();
        self.toast_actions.hide();
        self.toast_note.set_text(&note);
        self.toast_note.show();
        self.toast.show();
        if self.compact_pet() && !self.controls_open.get() {
            self.controls_open.set(true);
            self.sync_companion_layout();
        }
        self.toast_note.grab_focus();
    }
    fn save_toast_note(self: &Rc<Self>) {
        let Some(id) = self.toast_task.get() else {
            return;
        };
        let Some(task) = self.store.borrow().get(id).ok().flatten() else {
            return;
        };
        let note = self.toast_note.text().trim().to_owned();
        let result = self
            .store
            .borrow()
            .notes(id, &task.done_problem, &note, &task.done_action);
        match result {
            Ok(()) => {
                self.refresh();
                self.show_toast("Note saved", false, 2);
            }
            Err(error) => self.fail(error),
        }
    }
    fn undo_complete(self: &Rc<Self>) {
        let Some(undo) = self.undo.borrow_mut().take() else {
            return;
        };
        self.hide_toast();
        let result = {
            let mut store = self.store.borrow_mut();
            if undo.deleted {
                store.restore(undo.id)
            } else {
                store.reopen(undo.id, &undo.bucket, undo.position)
            }
            .and_then(|()| {
                if undo.was_active {
                    store.focus(undo.id)
                } else {
                    Ok(())
                }
            })
            .and_then(|()| store.set("task_in_progress", &undo.progress))
        };
        match result {
            Ok(()) => {
                self.refresh();
                if undo.was_active && self.timer.borrow().active == Some(undo.id) {
                    let mut timer = self.timer.borrow_mut();
                    timer.remaining = undo.remaining;
                    timer.running = undo.running;
                    timer.last = Instant::now();
                }
                self.update_timer_label();
            }
            Err(error) => self.fail(error),
        }
    }
    fn task_row(self: &Rc<Self>, task: &Task, rank: Option<usize>, max: usize) -> gtk::EventBox {
        let row = gtk::Box::new(Vertical, 5);
        class(&row, "card-row");
        if (self.is_focus_mode() && self.timer.borrow().active == Some(task.id))
            || (!self.is_focus_mode() && self.progress_id.get() == Some(task.id))
        {
            class(&row, "active-row");
        } else if self.is_focus_mode()
            && task.bucket == "today"
            && rank.is_some_and(|rank| rank >= max)
        {
            class(&row, "waiting-row");
        }
        row.set_border_width(0);
        let top = gtk::Box::new(Horizontal, 5);
        let name =
            if let Some(rank) = rank.filter(|_| self.is_focus_mode() && task.bucket == "today") {
                format!("#{} {}", rank + 1, task.title)
            } else {
                task.title.clone()
            };
        let title = label(&name, "section-title");
        title.set_hexpand(true);
        title.set_max_width_chars(48);
        let open = gtk::Button::new();
        class(&open, "task-title-open");
        open.set_hexpand(true);
        open.add(&title);
        open.set_tooltip_text(Some("Edit task"));
        let id = task.id;
        let weak = Rc::downgrade(self);
        open.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.edit_task(Some(id), false);
            }
        });
        top.pack_start(&open, true, true, 0);
        if self.is_focus_mode() {
            top.pack_end(
                &label(
                    if task.kind == "major" {
                        "Major"
                    } else {
                        "Support"
                    },
                    if task.kind == "major" {
                        "badge-major"
                    } else {
                        "badge-support"
                    },
                ),
                false,
                false,
                0,
            );
        }
        if !task.due_time.is_empty() {
            top.pack_end(&label(&task.due_time, "badge-due"), false, false, 4);
        }
        row.pack_start(&top, false, false, 0);
        if !task.next_step.is_empty() {
            row.pack_start(&label(&task.next_step, "hud-step"), false, false, 0);
        }
        if !task.description.is_empty() {
            let desc = label(&task.description, "hud-step");
            desc.set_max_width_chars(64);
            row.pack_start(&desc, false, false, 0);
        }
        if rank.is_some() && !task.scheduled_date.is_empty() {
            row.pack_start(
                &label(&format!("Scheduled · {}", task.scheduled_date), "hud-step"),
                false,
                false,
                0,
            );
        }
        let controls = gtk::Box::new(Horizontal, 4);
        row.pack_start(&controls, false, false, 0);
        let overflow = gtk::MenuButton::new();
        overflow.set_label("⋯");
        class(&overflow, "fa-btn-ghost");
        top.pack_end(&overflow, false, false, 0);
        let menu = gtk::Menu::new();
        let id = task.id;
        for (text, action) in [
            (
                if task.bucket == "done" {
                    "Reopen"
                } else {
                    "Start"
                },
                0,
            ),
            ("Edit", 1),
            ("Subtasks", 2),
            ("BB", 3),
            (
                if task.bucket == "done" {
                    "Notes"
                } else {
                    "Done"
                },
                4,
            ),
            (
                if task.bucket == "inbox" {
                    "Today"
                } else {
                    "Inbox"
                },
                5,
            ),
            ("↑", 6),
            ("↓", 7),
            ("Delete", 8),
            (
                if self.progress_id.get() == Some(id) {
                    "Clear in progress"
                } else {
                    "Mark in progress"
                },
                9,
            ),
        ] {
            if action == 9 && self.is_focus_mode() {
                continue;
            }
            if action == 0 && task.bucket != "done" && !self.is_focus_mode() {
                continue;
            }
            let is_done = task.bucket == "done";
            let weak = Rc::downgrade(self);
            let activate = move || {
                if let Some(v) = weak.upgrade() {
                    match action {
                        0 => {
                            if is_done {
                                v.change(|s| s.move_bucket(id, "today"));
                                return;
                            }
                            let is_active = v.timer.borrow().active == Some(id);
                            if is_active {
                                v.toggle_timer();
                                v.refresh();
                            } else {
                                v.change(|s| s.focus(id));
                                v.timer.borrow_mut().running = true;
                                v.timer.borrow_mut().last = Instant::now();
                                v.refresh();
                            }
                        }
                        9 => v.mark_progress(if v.progress_id.get() == Some(id) {
                            None
                        } else {
                            Some(id)
                        }),
                        1 => v.edit_task(Some(id), false),
                        2 => v.subtasks(id),
                        3 => v.links(id),
                        4 => {
                            let done = v
                                .store
                                .borrow()
                                .get(id)
                                .ok()
                                .flatten()
                                .is_some_and(|t| t.bucket == "done");
                            if done {
                                v.done_notes(id);
                            } else {
                                v.complete_task(id);
                            }
                        }
                        5 => {
                            let bucket = v.store.borrow().get(id).ok().flatten().map(|t| {
                                if t.bucket == "inbox" {
                                    "today"
                                } else {
                                    "inbox"
                                }
                            });
                            if let Some(bucket) = bucket {
                                v.change(|s| s.move_bucket(id, bucket));
                            }
                        }
                        6 => v.change(|s| s.shift(id, -1)),
                        7 => v.change(|s| s.shift(id, 1)),
                        _ => {
                            if v.confirm("Delete this task, its subtasks, and linked BB threads?") {
                                v.change(|s| s.delete(id));
                            }
                        }
                    }
                }
            };
            if action == 0 || action == 4 {
                let b = button(
                    if action == 4 && task.bucket != "done" {
                        "Done"
                    } else {
                        text
                    },
                    "fa-btn-ghost",
                );
                if action == 0 && self.timer.borrow().active == Some(task.id) {
                    b.set_label(if self.timer.borrow().running {
                        "Pause"
                    } else {
                        "Start"
                    });
                }
                b.connect_clicked(move |_| activate());
                controls.pack_start(&b, false, false, 0);
            } else {
                let item = gtk::MenuItem::with_label(match action {
                    1 => "Edit task",
                    2 => "Subtasks",
                    3 => "Thread BB",
                    5 => {
                        if task.bucket == "inbox" {
                            "Move to Today"
                        } else {
                            "Move to Inbox"
                        }
                    }
                    6 => "Move up",
                    7 => "Move down",
                    9 => text,
                    _ => "Delete task",
                });
                item.connect_activate(move |_| activate());
                menu.append(&item);
            }
        }
        menu.show_all();
        overflow.set_popup(Some(&menu));
        task_context(&row, &menu)
    }
    fn confirm(&self, message: &str) -> bool {
        let dialog = gtk::MessageDialog::new(
            Some(&self.hud),
            gtk::DialogFlags::MODAL,
            gtk::MessageType::Question,
            gtk::ButtonsType::OkCancel,
            message,
        );
        let result = dialog.run() == gtk::ResponseType::Ok;
        dispose(dialog);
        result
    }
    pub fn show_queue(&self) {
        self.notebook.set_current_page(Some(0));
        self.queue.show_all();
        self.queue.present();
    }
    pub fn capture(self: &Rc<Self>) {
        self.edit_task(None, false);
    }
    pub fn interrupt(self: &Rc<Self>) {
        self.edit_task(None, true);
    }
    fn dialog(&self, title: &str) -> gtk::Dialog {
        let dialog = gtk::Dialog::with_buttons(
            Some(title),
            Some(&self.hud),
            gtk::DialogFlags::MODAL,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Save", gtk::ResponseType::Accept),
            ],
        );
        dialog.set_default_response(gtk::ResponseType::Accept);
        if let Some(accept) = dialog.widget_for_response(gtk::ResponseType::Accept) {
            class(&accept, "fa-btn-primary");
        }
        if let Some(cancel) = dialog.widget_for_response(gtk::ResponseType::Cancel) {
            class(&cancel, "fa-btn-ghost");
        }
        dialog.set_default_size(420, 300);
        dialog.content_area().set_border_width(16);
        dialog.content_area().set_spacing(10);
        dialog
    }
    fn edit_task(self: &Rc<Self>, id: Option<i64>, interrupt: bool) {
        self.edit_task_for(id, interrupt, None);
    }
    fn edit_task_for(self: &Rc<Self>, id: Option<i64>, interrupt: bool, day: Option<String>) {
        let interrupt = interrupt && self.is_focus_mode();
        let existing = id.and_then(|id| self.store.borrow().get(id).ok().flatten());
        let initial_images = match id.map(|id| self.store.borrow().task_images(id)).transpose() {
            Ok(images) => images.unwrap_or_default(),
            Err(error) => {
                self.fail(error);
                return;
            }
        };
        let dialog = self.dialog(if interrupt {
            "Interrupt task"
        } else if id.is_some() {
            "Edit task"
        } else {
            "New task"
        });
        class(&dialog, "task-editor");
        dialog.set_default_size(460, -1);
        dialog.set_resizable(false);
        let area = dialog.content_area();
        area.set_spacing(10);
        let heading = gtk::Box::new(Horizontal, 10);
        let intro = gtk::Box::new(Vertical, 3);
        intro.pack_start(
            &label(
                if interrupt {
                    "Interrupt task"
                } else if id.is_some() {
                    "Edit task"
                } else {
                    "New task"
                },
                "panel-heading",
            ),
            false,
            false,
            0,
        );
        heading.pack_start(&intro, true, true, 0);
        area.pack_start(&heading, false, false, 0);
        let title = gtk::Entry::new();
        title.set_widget_name("task-title-input");
        title.set_placeholder_text(Some("e.g. Review the release checklist"));
        title.set_activates_default(true);
        let step = gtk::Entry::new();
        step.set_placeholder_text(Some("Next action"));
        step.set_activates_default(true);
        let due = gtk::Entry::new();
        due.set_placeholder_text(Some("HH:MM"));
        due.set_activates_default(true);
        due.set_input_purpose(gtk::InputPurpose::Digits);
        let date = gtk::Entry::new();
        date.set_placeholder_text(Some("No date"));
        date.set_width_chars(12);
        date.set_activates_default(true);
        date.set_text(&day.unwrap_or_else(focus_anchor_core::calendar::today));
        let kind = gtk::ComboBoxText::new();
        kind.append(Some("support"), "Quick task");
        kind.append(Some("major"), "Larger task");
        kind.set_active_id(Some("support"));
        kind.set_hexpand(true);
        let bucket = gtk::ComboBoxText::new();
        bucket.append(Some("today"), "Today");
        bucket.append(Some("inbox"), "Inbox · later");
        bucket.set_active_id(Some("today"));
        bucket.set_hexpand(true);
        let buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
        let description = gtk::TextView::with_buffer(&buffer);
        description.set_wrap_mode(gtk::WrapMode::WordChar);
        description.set_top_margin(8);
        description.set_bottom_margin(8);
        description.set_left_margin(8);
        description.set_right_margin(8);
        description.set_size_request(-1, 64);
        if let Some(task) = &existing {
            title.set_text(&task.title);
            step.set_text(&task.next_step);
            due.set_text(&task.due_time);
            date.set_text(&task.scheduled_date);
            kind.set_active_id(Some(&task.kind));
            bucket.set_active_id(Some(if task.bucket == "inbox" {
                "inbox"
            } else {
                "today"
            }));
            buffer.set_text(&task.description);
        }
        if id.is_none() && !interrupt {
            if date.text().as_str() > focus_anchor_core::calendar::today().as_str() {
                bucket.set_active_id(Some("inbox"));
            }
            let queue = bucket.clone();
            date.connect_changed(move |date| {
                if date.text().as_str() > focus_anchor_core::calendar::today().as_str() {
                    queue.set_active_id(Some("inbox"));
                }
            });
        }
        area.pack_start(&form_field("Task title", &title, None), false, false, 0);
        let choices = gtk::Box::new(Horizontal, 12);
        choices.set_homogeneous(true);
        if self.is_focus_mode() {
            choices.pack_start(&form_field("Task size", &kind, None), true, true, 0);
        }
        choices.pack_start(&form_field("Add to", &bucket, None), true, true, 0);
        bucket.set_sensitive(id.is_none() && !interrupt);
        if interrupt {
            bucket.set_active_id(Some("today"));
        }
        area.pack_start(&choices, false, false, 0);
        let dates = gtk::Box::new(Horizontal, 6);
        dates.pack_start(&date, true, true, 0);
        let picker = gtk::MenuButton::new();
        class(&picker, "fa-btn");
        picker.set_image(Some(&gtk::Image::from_icon_name(
            Some("x-office-calendar-symbolic"),
            gtk::IconSize::Menu,
        )));
        picker.set_tooltip_text(Some("Choose scheduled date"));
        let popover = gtk::Popover::new(Some(&picker));
        let calendar = gtk::Calendar::new();
        let initial = chrono::NaiveDate::parse_from_str(&date.text(), "%Y-%m-%d")
            .unwrap_or_else(|_| chrono::Local::now().date_naive());
        {
            use chrono::Datelike;
            calendar.select_month(initial.month0(), initial.year() as u32);
            calendar.select_day(initial.day());
        }
        popover.add(&calendar);
        calendar.show();
        picker.set_popover(Some(&popover));
        let selected_date = date.clone();
        let close = popover.clone();
        calendar.connect_day_selected(move |calendar| {
            let (y, m, d) = calendar.date();
            selected_date.set_text(&format!("{y:04}-{:02}-{d:02}", m + 1));
            close.popdown();
        });
        dates.pack_start(&picker, false, false, 0);
        area.pack_start(&form_field("Scheduled date", &dates, None), false, false, 0);
        let details = gtk::Expander::new(Some("More details · optional"));
        let fields = gtk::Box::new(Vertical, 8);
        fields.set_margin_top(6);
        fields.pack_start(&form_field("Next step", &step, None), false, false, 0);
        fields.pack_start(&form_field("Due time", &due, None), false, false, 0);
        details.add(&fields);
        details.set_expanded(
            existing
                .as_ref()
                .is_some_and(|t| !t.next_step.is_empty() || !t.due_time.is_empty()),
        );
        let image_picker =
            crate::task_images::ImagePicker::new(&dialog, &description, initial_images);
        let notes = gtk::Box::new(Vertical, 4);
        class(&notes, "notes-editor");
        notes.pack_start(&scroll(&description), false, false, 0);
        notes.pack_start(&image_picker.widget, false, false, 0);
        area.pack_start(
            &form_field(
                "Notes",
                &notes,
                Some("Write a note or paste an image · Ctrl+V"),
            ),
            false,
            false,
            0,
        );
        area.pack_start(&details, false, false, 0);
        let error = label("", "form-error");
        error.set_line_wrap(true);
        error.set_ellipsize(pango::EllipsizeMode::None);
        error.set_no_show_all(true);
        area.pack_start(&error, false, false, 0);
        if let Some(button) = dialog
            .widget_for_response(gtk::ResponseType::Accept)
            .and_then(|w| w.downcast::<gtk::Button>().ok())
        {
            button.set_label(if interrupt {
                "Start task"
            } else if id.is_some() {
                "Save changes"
            } else {
                "Add task"
            });
        }
        let form = gtk::Box::new(Vertical, 10);
        for child in area.children() {
            area.remove(&child);
            form.pack_start(&child, false, false, 0);
        }
        let body = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        body.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        body.set_propagate_natural_height(true);
        let available = gdk::Display::default()
            .and_then(|display| display.primary_monitor().or_else(|| display.monitor(0)))
            .map_or(600, |monitor| {
                (monitor.workarea().height() - 140).clamp(280, 760)
            });
        body.set_max_content_height(available);
        body.add(&form);
        area.pack_start(&body, true, true, 0);
        dialog.connect_key_press_event(|dialog, event| {
            if event.state().contains(gdk::ModifierType::CONTROL_MASK)
                && matches!(
                    event.keyval(),
                    gdk::keys::constants::Return | gdk::keys::constants::KP_Enter
                )
            {
                dialog.response(gtk::ResponseType::Accept);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        dialog.show_all();
        title.grab_focus();
        while dialog.run() == gtk::ResponseType::Accept {
            error.hide();
            title.style_context().remove_class("invalid");
            date.style_context().remove_class("invalid");
            due.style_context().remove_class("invalid");
            if title.text().trim().is_empty() {
                error.set_text("Enter a task title to continue.");
                error.show();
                class(&title, "invalid");
                title.grab_focus();
                continue;
            }
            if focus_anchor_core::calendar::validate_date(date.text().trim()).is_err() {
                error.set_text("Choose a valid date or use YYYY-MM-DD.");
                error.show();
                class(&date, "invalid");
                date.grab_focus();
                continue;
            }
            if !due.text().trim().is_empty()
                && chrono::NaiveTime::parse_from_str(due.text().trim(), "%H:%M").is_err()
            {
                details.set_expanded(true);
                error.set_text("Enter the due time as HH:MM, for example 14:00.");
                error.show();
                class(&due, "invalid");
                due.grab_focus();
                continue;
            }
            let result = {
                let mut s = self.store.borrow_mut();
                let kind = kind.active_id().unwrap_or_else(|| "support".into());
                let bucket = bucket.active_id().unwrap_or_else(|| "today".into());
                s.with_images(&image_picker.images.borrow(), |s| {
                    if let Some(id) = id {
                        s.edit(
                            id,
                            &title.text(),
                            &kind,
                            &step.text(),
                            &text(&buffer),
                            &due.text(),
                        )?;
                        s.schedule_task(id, date.text().trim())?;
                        Ok((id, ()))
                    } else {
                        let id = s.add_on(
                            &title.text(),
                            &kind,
                            &bucket,
                            &step.text(),
                            &text(&buffer),
                            &due.text(),
                            interrupt,
                            date.text().trim(),
                        )?;
                        Ok((id, ()))
                    }
                })
            };
            match result {
                Ok(()) => {
                    self.refresh();
                    if interrupt {
                        self.timer.borrow_mut().running = true;
                        self.timer.borrow_mut().last = Instant::now();
                        self.update_timer_label();
                    }
                    break;
                }
                Err(e) => {
                    error.set_text(&e.to_string());
                    error.show();
                }
            }
        }
        dispose(dialog);
    }
    fn subtasks(self: &Rc<Self>, id: i64) {
        let dialog = self.dialog("Subtasks");
        let list = gtk::Box::new(Vertical, 6);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Add subtask"));
        let add = button("Add", "fa-btn-primary");
        let row = gtk::Box::new(Horizontal, 6);
        row.pack_start(&entry, true, true, 0);
        row.pack_start(&add, false, false, 0);
        dialog.content_area().pack_start(&row, false, false, 0);
        dialog
            .content_area()
            .pack_start(&scroll(&list), true, true, 0);
        let refresh: Rc<dyn Fn()> = {
            let weak = Rc::downgrade(self);
            let list = list.clone();
            Rc::new(move || {
                clear(&list);
                if let Some(v) = weak.upgrade()
                    && let Ok(items) = v.store.borrow().subtasks(id)
                {
                    for item in items {
                        let row = gtk::Box::new(Horizontal, 6);
                        let check = gtk::CheckButton::with_label(&item.title);
                        check.set_active(item.done);
                        let remove = button("×", "fa-btn-ghost");
                        let weak = Rc::downgrade(&v);
                        check.connect_toggled(move |_| {
                            if let Some(v) = weak.upgrade() {
                                let result = v.store.borrow().toggle_subtask(item.id);
                                if let Err(e) = result {
                                    v.fail(e);
                                }
                            }
                        });
                        let weak = Rc::downgrade(&v);
                        let row_weak = row.downgrade();
                        remove.connect_clicked(move |_| {
                            if let Some(v) = weak.upgrade() {
                                let result = v.store.borrow().delete_subtask(item.id);
                                match result {
                                    Ok(()) => {
                                        if let Some(row) = row_weak.upgrade() {
                                            dispose(row);
                                        }
                                    }
                                    Err(e) => v.fail(e),
                                }
                            }
                        });
                        row.pack_start(&check, true, true, 0);
                        row.pack_end(&remove, false, false, 0);
                        list.pack_start(&row, false, false, 0);
                    }
                }
                list.show_all();
            })
        };
        refresh();
        let weak = Rc::downgrade(self);
        let refresh_add = refresh.clone();
        add.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                let result = v.store.borrow().add_subtask(id, &entry.text());
                match result {
                    Ok(()) => {
                        entry.set_text("");
                        refresh_add();
                    }
                    Err(e) => v.fail(e),
                }
            }
        });
        dialog.show_all();
        dialog.run();
        dispose(dialog);
        self.refresh();
    }
    fn active_links(self: &Rc<Self>) {
        let id = self.timer.borrow().active;
        if let Some(id) = id {
            self.links(id);
        }
    }
    fn links(self: &Rc<Self>, id: i64) {
        let dialog = self.dialog("Linked BB threads");
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Thread ID or BB thread URL"));
        dialog.content_area().pack_start(&entry, false, false, 0);
        if let Ok(links) = self.store.borrow().links(id) {
            for link in links {
                let row = gtk::Box::new(Horizontal, 6);
                let open = button(&format!("{} {}", link.id, link.title), "fa-btn-ghost");
                let thread = link.id.clone();
                open.connect_clicked(move |_| open_thread(&thread));
                let remove = button("Unlink", "fa-btn-ghost");
                let weak = Rc::downgrade(self);
                let row_weak = row.downgrade();
                remove.connect_clicked(move |_| {
                    if let Some(v) = weak.upgrade() {
                        let result = v.store.borrow().unlink(id, &link.id);
                        if let Err(e) = result {
                            v.fail(e);
                        } else if let Some(row) = row_weak.upgrade() {
                            dispose(row);
                        }
                    }
                });
                row.pack_start(&open, true, true, 0);
                row.pack_end(&remove, false, false, 0);
                dialog.content_area().pack_start(&row, false, false, 0);
            }
        }
        let choose = gtk::ComboBoxText::new();
        choose.append(Some(""), "Choose a detected thread");
        for s in self.sessions.borrow().iter().filter(|s| s.source == "BB") {
            choose.append(Some(&s.id), &s.title);
        }
        choose.set_active(Some(0));
        let entry_clone = entry.clone();
        choose.connect_changed(move |combo| {
            if let Some(id) = combo.active_id().filter(|id| !id.is_empty()) {
                entry_clone.set_text(&id);
            }
        });
        dialog.content_area().pack_start(&choose, false, false, 0);
        dialog.show_all();
        if dialog.run() == gtk::ResponseType::Accept && !entry.text().trim().is_empty() {
            let title = self
                .sessions
                .borrow()
                .iter()
                .find(|s| Some(s.id.clone()) == store::thread_id(&entry.text()))
                .map(|s| s.title.clone())
                .unwrap_or_default();
            self.change(|s| s.link(id, &entry.text(), &title));
        }
        dispose(dialog);
    }
    fn done_notes(self: &Rc<Self>, id: i64) {
        let Some(task) = self.store.borrow().get(id).ok().flatten() else {
            return;
        };
        let dialog = self.dialog("Completion notes");
        let mut buffers = vec![];
        for (name, value) in [
            ("Problem", task.done_problem),
            ("Solution", task.done_solution),
            ("Action", task.done_action),
        ] {
            dialog
                .content_area()
                .pack_start(&label(name, "hud-step"), false, false, 0);
            let buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
            buffer.set_text(&value);
            let view = gtk::TextView::with_buffer(&buffer);
            view.set_size_request(-1, 70);
            view.set_wrap_mode(gtk::WrapMode::WordChar);
            dialog
                .content_area()
                .pack_start(&scroll(&view), true, true, 0);
            buffers.push(buffer);
        }
        dialog.show_all();
        if dialog.run() == gtk::ResponseType::Accept {
            self.change(|s| {
                s.notes(
                    id,
                    &text(&buffers[0]),
                    &text(&buffers[1]),
                    &text(&buffers[2]),
                )
            });
        }
        dispose(dialog);
    }
    fn rotate(self: &Rc<Self>) {
        self.change(Store::rotate);
    }
    fn quick_wins(self: &Rc<Self>) {
        self.change(Store::quick_wins);
    }
    fn export(&self) {
        let dialog = gtk::FileChooserDialog::new(
            Some("Export Markdown"),
            Some(&self.queue),
            gtk::FileChooserAction::Save,
        );
        dialog.add_buttons(&[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Export", gtk::ResponseType::Accept),
        ]);
        let scope = gtk::ComboBoxText::new();
        for (id, title) in [
            ("week", "This week"),
            ("today", "Today"),
            ("all", "All completed tasks"),
        ] {
            scope.append(Some(id), title);
        }
        scope.set_active_id(Some("week"));
        dialog.content_area().pack_start(&scope, false, false, 0);
        scope.show();
        dialog.set_current_name("focus-anchor.md");
        dialog.set_do_overwrite_confirmation(true);
        if dialog.run() == gtk::ResponseType::Accept
            && let Some(path) = dialog.filename()
        {
            match self
                .store
                .borrow()
                .report(scope.active_id().as_deref().unwrap_or("week"))
                .and_then(|text| {
                    fs::write(path, text)?;
                    Ok(())
                }) {
                Ok(()) => self.banner.set_text("Export saved"),
                Err(e) => self.fail(e),
            }
        }
        dispose(dialog);
    }
    fn settings(self: &Rc<Self>) {
        let page = gtk::Box::new(Vertical, 10);
        page.set_border_width(16);
        page.pack_start(&form_field("Mode", &self.mode, Some("Focus timer for timed work; Task list for tasks without a timer. Applies immediately.")), false, false, 0);
        let width = gtk::SpinButton::with_range(280.0, 440.0, 20.0);
        width.set_value(
            self.prefs.borrow()["width"]
                .as_i64()
                .unwrap_or(320)
                .clamp(280, 440) as f64,
        );
        let weak = Rc::downgrade(self);
        width.connect_value_changed(move |width| {
            if let Some(v) = weak.upgrade() {
                let size = width.value_as_int().clamp(280, 440);
                v.prefs.borrow_mut()["width"] = json!(size);
                v.sync_companion_layout();
                v.persist();
            }
        });
        page.pack_start(
            &form_field(
                "Panel width",
                &width,
                Some("280–440 pixels. Changes apply immediately."),
            ),
            false,
            false,
            0,
        );
        let startup = gtk::CheckButton::with_label("Open Anchor at login");
        startup.set_active(desktop::autostart_enabled());
        startup.set_tooltip_text(Some(
            "Start Anchor automatically when you sign in to your desktop. Applies immediately.",
        ));
        let weak = Rc::downgrade(self);
        startup.connect_toggled(move |button| {
            let enabled = button.is_active();
            let actual = desktop::autostart_enabled();
            if enabled == actual {
                return;
            }
            if let Err(error) = desktop::set_autostart(enabled) {
                button.set_active(actual);
                if let Some(v) = weak.upgrade() {
                    v.fail(error);
                }
                return;
            }
            if let Some(v) = weak.upgrade()
                && let Err(error) = v
                    .store
                    .borrow()
                    .set("autostart", if enabled { "1" } else { "0" })
            {
                v.fail(error);
            }
        });
        page.pack_start(&startup, false, false, 0);
        let motion = gtk::CheckButton::with_label("Animate working indicator");
        motion.set_active(self.activity_motion.get());
        motion.set_tooltip_text(Some(
            "Small character animation while working. Respects the desktop animation preference.",
        ));
        let weak = Rc::downgrade(self);
        motion.connect_toggled(move |motion| {
            if let Some(v) = weak.upgrade() {
                if let Err(error) = v.store.borrow().set(
                    "activity_animation",
                    if motion.is_active() { "1" } else { "0" },
                ) {
                    v.fail(error);
                    return;
                }
                v.activity_motion.set(motion.is_active());
                v.update_working_markers(0);
            }
        });
        page.pack_start(&motion, false, false, 0);
        page.pack_start(&self.show_pet, false, false, 0);
        let choose = button("Choose pet…", "fa-btn");
        choose.set_halign(gtk::Align::Start);
        let weak = Rc::downgrade(self);
        choose.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.choose_pet();
            }
        });
        page.pack_start(&choose, false, false, 0);
        let focus_fields = gtk::Box::new(Vertical, 10);
        page.pack_start(&focus_fields, false, false, 0);
        let mut fields = vec![];
        for (key, name) in [
            ("timebox_minutes", "Timebox (minutes)"),
            ("max_active_today", "Today work-in-progress limit"),
            ("chat_detour_seconds", "Chat grace period (seconds)"),
            (
                "entertainment_detour_seconds",
                "Distraction grace period (seconds)",
            ),
            ("chat_keywords", "Chat keywords"),
            ("entertainment_keywords", "Distraction keywords"),
        ] {
            focus_fields.pack_start(&label(name, "hud-step"), false, false, 0);
            let entry = gtk::Entry::new();
            entry.set_text(&self.store.borrow().setting(key));
            focus_fields.pack_start(&entry, false, false, 0);
            fields.push((key, entry));
        }
        let guard = gtk::CheckButton::with_label("Detour Guard");
        guard.set_active(self.store.borrow().setting("guard_enabled") == "1");
        focus_fields.pack_start(&guard, false, false, 0);
        let save = button("Save", "fa-btn-primary");
        let weak = Rc::downgrade(self);
        save.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                for (key, entry) in &fields {
                    if (key.ends_with("minutes")
                        || key.ends_with("seconds")
                        || *key == "max_active_today")
                        && entry
                            .text()
                            .parse::<u64>()
                            .ok()
                            .filter(|n| *n > 0 && *n <= 86400)
                            .is_none()
                    {
                        v.fail("Enter a valid positive number");
                        return;
                    }
                }
                let result = (|| -> Result<()> {
                    let store = v.store.borrow();
                    for (key, entry) in &fields {
                        store.set(key, &entry.text())?;
                    }
                    store.set("guard_enabled", if guard.is_active() { "1" } else { "0" })?;
                    Ok(())
                })();
                match result {
                    Ok(()) => {
                        v.banner.set_text("Settings saved");
                        v.refresh();
                    }
                    Err(e) => v.fail(e),
                }
            }
        });
        focus_fields.pack_start(&save, false, false, 0);
        focus_fields.show_all();
        focus_fields.set_no_show_all(true);
        focus_fields.set_visible(self.is_focus_mode());
        self.mode.connect_changed(move |mode| {
            focus_fields.set_visible(mode.active_id().as_deref() != Some("tasks"))
        });
        let claude = button("Connect Claude activity", "fa-btn");
        let weak = Rc::downgrade(self);
        claude.connect_clicked(move |_|{if let Some(v)=weak.upgrade()&& v.confirm("Add Focus Anchor status hooks to Claude? Existing settings will be preserved and backed up."){match std::env::current_exe().map_err(|e|e.into()).and_then(|exe|hooks::install(&hooks::default_settings(),&exe)){Ok(_)=>v.banner.set_text("Claude hooks installed. Start a new session to see activity."),Err(e)=>v.fail(e)}}});
        page.pack_start(&claude, false, false, 0);
        let quit = button("Quit achor", "fa-btn");
        let weak = Rc::downgrade(self);
        quit.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.shutdown();
                v.app.quit();
            }
        });
        page.pack_start(&quit, false, false, 0);
        page.pack_start(
            &label("Keyboard shortcuts", "section-title"),
            false,
            false,
            12,
        );
        page.pack_start(
            &label("While Anchor is focused", "field-hint"),
            false,
            false,
            0,
        );
        for (key, action) in [
            ("Ctrl+N", "Add task"),
            ("Ctrl+1", "Tasks"),
            ("Ctrl+2", "Activity"),
            ("Ctrl+3", "Calendar"),
            ("Ctrl+,", "Settings"),
            ("Esc", "Close the card, entry, Activity, or window"),
        ] {
            let row = gtk::Box::new(Horizontal, 12);
            row.pack_start(&label(action, "hud-step"), true, true, 0);
            row.pack_end(&label(key, "hud-step"), false, false, 0);
            page.pack_start(&row, false, false, 0);
        }
        self.notebook
            .append_page(&scroll(&page), Some(&gtk::Label::new(Some("Settings"))));
    }
    fn load_saved_pet(&self) {
        *self.animation.borrow_mut() = None;
        if self.show_pet.is_active() {
            let path = self.prefs.borrow()["petManifest"]
                .as_str()
                .map(PathBuf::from);
            let size = self.prefs.borrow()["size"].as_i64().unwrap_or(48) as i32;
            let loaded = path
                .map_or_else(pets::default_pet, |path| {
                    focus_anchor_core::petpacks::read_manifest(&path, "Selected")
                })
                .and_then(|pet| Ok((Sprite::load(&pet, size)?, pet)));
            match loaded {
                Ok((sprite, pet)) => {
                    self.image.set_tooltip_text(Some(&format!(
                        "{} · click for shortcuts · drag to move",
                        pet.name
                    )));
                    self.image.set_from_pixbuf(Some(sprite.frame(0, 0)));
                    *self.animation.borrow_mut() = Some(Animation {
                        sprite,
                        index: 0,
                        last_row: 0,
                        last_frame: Instant::now(),
                    });
                }
                Err(error) => self.fail(error),
            }
        }
        self.sync_companion_layout();
    }
    fn pet_tile(pet: Option<&pets::Pet>) -> gtk::Box {
        let tile = gtk::Box::new(Vertical, 6);
        tile.set_size_request(112, 138);
        tile.set_border_width(10);
        let preview = gtk::Image::new();
        preview.set_size_request(72, 80);
        if let Some(pet) = pet
            && let Ok(sprite) = Sprite::load(pet, 72)
        {
            preview.set_from_pixbuf(Some(sprite.frame(0, 0)));
        }
        tile.pack_start(&preview, true, true, 0);
        let title = pet.map(|p| p.name.as_str()).unwrap_or("None");
        let name = label(title, "section-title");
        name.set_max_width_chars(16);
        tile.pack_start(&name, false, false, 0);
        tile.pack_start(
            &label(
                pet.map(|p| {
                    if p.source == "Default" {
                        "Default"
                    } else {
                        p.source.as_str()
                    }
                })
                .unwrap_or("Controls only"),
                "hud-step",
            ),
            false,
            false,
            0,
        );
        tile
    }
    fn choose_pet(self: &Rc<Self>) {
        let dialog = self.dialog("Choose pet");
        dialog.set_default_size(460, 420);
        if let Some(button) = dialog
            .widget_for_response(gtk::ResponseType::Accept)
            .and_then(|w| w.downcast::<gtk::Button>().ok())
        {
            button.set_label("Use pet");
        }
        let toolbar = gtk::Box::new(Horizontal, 8);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search pets"));
        search.set_hexpand(true);
        toolbar.pack_start(&search, true, true, 0);
        let import = button("Import…", "fa-btn");
        toolbar.pack_end(&import, false, false, 0);
        dialog.content_area().pack_start(&toolbar, false, false, 0);
        let choices: Rc<RefCell<Vec<Option<pets::Pet>>>> = Rc::new(RefCell::new(
            std::iter::once(None)
                .chain(pets::discover().into_iter().map(Some))
                .collect(),
        ));
        let flow = gtk::FlowBox::new();
        flow.set_selection_mode(gtk::SelectionMode::Single);
        flow.set_max_children_per_line(3);
        flow.set_min_children_per_line(2);
        flow.set_column_spacing(8);
        flow.set_row_spacing(8);
        flow.set_activate_on_single_click(true);
        class(&flow, "pet-picker");
        let wanted = self.prefs.borrow()["petManifest"]
            .as_str()
            .map(PathBuf::from);
        let mut selected = 0;
        for (index, pet) in choices.borrow().iter().enumerate() {
            flow.insert(&Self::pet_tile(pet.as_ref()), -1);
            if let Some(child) = flow.child_at_index(index as i32) {
                child.set_tooltip_text(Some(
                    &pet.as_ref()
                        .map(|p| format!("{} {}", p.name, p.source))
                        .unwrap_or("None".into()),
                ));
            }
            if pet.as_ref().map(|p| &p.manifest) == wanted.as_ref() {
                selected = index;
            }
        }
        if let Some(child) = flow.child_at_index(selected as i32) {
            flow.select_child(&child);
        }
        let search_filter = search.clone();
        flow.set_filter_func(Some(Box::new(move |child| {
            child
                .tooltip_text()
                .unwrap_or_default()
                .to_lowercase()
                .contains(&search_filter.text().to_lowercase())
        })));
        let flow_search = flow.clone();
        search.connect_search_changed(move |_| flow_search.invalidate_filter());
        let viewport = scroll(&flow);
        viewport.set_min_content_height(270);
        dialog.content_area().pack_start(&viewport, true, true, 0);
        let weak = Rc::downgrade(self);
        let flow_import = flow.clone();
        let choices_import = choices.clone();
        let dialog_import = dialog.downgrade();
        let search_import = search.clone();
        import.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                let chooser = gtk::FileChooserDialog::new(
                    Some("Import pet"),
                    dialog_import.upgrade().as_ref(),
                    gtk::FileChooserAction::Open,
                );
                chooser.add_buttons(&[
                    ("Cancel", gtk::ResponseType::Cancel),
                    ("Import", gtk::ResponseType::Accept),
                ]);
                let filter = gtk::FileFilter::new();
                filter.set_name(Some("Pet packages (*.zip, pet.json)"));
                filter.add_pattern("*.zip");
                filter.add_pattern("pet.json");
                chooser.add_filter(filter);
                if chooser.run() == gtk::ResponseType::Accept
                    && let Some(path) = chooser.filename()
                {
                    match pets::import(&path, &store::data_dir().join("pets")) {
                        Ok(pet) => {
                            let index = choices_import.borrow().len();
                            flow_import.insert(&Self::pet_tile(Some(&pet)), -1);
                            if let Some(child) = flow_import.child_at_index(index as i32) {
                                child.set_tooltip_text(Some(&format!("{} Imported", pet.name)));
                                flow_import.select_child(&child);
                            }
                            choices_import.borrow_mut().push(Some(pet));
                            search_import.set_text("");
                            flow_import.invalidate_filter();
                            flow_import.show_all();
                        }
                        Err(e) => {
                            let message = gtk::MessageDialog::new(
                                Some(&chooser),
                                gtk::DialogFlags::MODAL,
                                gtk::MessageType::Error,
                                gtk::ButtonsType::Close,
                                &e.to_string(),
                            );
                            message.run();
                            dispose(message);
                            v.fail(e);
                        }
                    }
                }
                dispose(chooser);
            }
        });
        dialog.show_all();
        search.grab_focus();
        if dialog.run() == gtk::ResponseType::Accept {
            let selected = flow
                .selected_children()
                .first()
                .and_then(|child| choices.borrow().get(child.index() as usize).cloned())
                .flatten();
            match selected {
                Some(pet) => {
                    self.prefs.borrow_mut()["petMode"] = json!(if pet.source == "Default" {
                        "default"
                    } else {
                        "custom"
                    });
                    self.prefs.borrow_mut()["petManifest"] = json!(pet.manifest);
                    if let Err(e) = self.store.borrow().set("pet_enabled", "1") {
                        self.fail(e);
                    }
                    if self.show_pet.is_active() {
                        self.load_saved_pet();
                    } else {
                        self.show_pet.set_active(true);
                    }
                }
                None => {
                    self.prefs.borrow_mut()["petMode"] = json!("none");
                    self.show_pet.set_active(false);
                    *self.animation.borrow_mut() = None;
                    self.image.hide();
                }
            }
            self.refresh_pet_cards();
            self.persist();
        }
        dispose(dialog);
    }
    fn pet_menu(self: &Rc<Self>, event: &gdk::EventButton) {
        self.quick_menu(event);
    }

    fn card(
        &self,
        title: &str,
        subtitle: &str,
        kind: &str,
        thread: Option<String>,
        source: &str,
    ) -> gtk::Widget {
        let card = gtk::Box::new(Horizontal, 8);
        class(&card, "pet-stack-card");
        let icon = crate::icons::source(source);
        icon.set_valign(gtk::Align::Start);
        icon.set_margin_top(2);
        icon.set_tooltip_text(Some(source));
        card.pack_start(&icon, false, false, 0);
        let body = gtk::Box::new(Vertical, 2);
        body.set_hexpand(true);
        card.pack_start(&body, true, true, 0);
        let status = self.working_marker(kind);
        status.set_valign(gtk::Align::Start);
        card.pack_end(&status, false, false, 0);
        class(&card, kind);
        let name = label(title, "pet-stack-title");
        name.set_max_width_chars(28);
        name.set_tooltip_text(Some(title));
        let sub = label(subtitle, "pet-stack-sub");
        sub.set_max_width_chars(30);
        sub.set_tooltip_text(Some(subtitle));
        body.pack_start(&name, false, false, 0);
        if !subtitle.is_empty() {
            body.pack_start(&sub, false, false, 0);
        }
        if let Some(id) = thread {
            let button = gtk::Button::new();
            class(&button, "pet-card-open");
            button.add(&card);
            button.connect_clicked(move |_| open_thread(&id));
            button.upcast()
        } else {
            card.upcast()
        }
    }
    fn show_calendar(self: &Rc<Self>) {
        self.show_queue();
        self.notebook.set_current_page(Some(4));
        self.refresh_calendar();
    }
    fn refresh_calendar(self: &Rc<Self>) {
        let (year, month, day) = self.calendar.date();
        let date = format!("{year:04}-{:02}-{day:02}", month + 1);
        let prefix = &date[..7];
        self.calendar.clear_marks();
        if let Ok(counts) = self.store.borrow().calendar_counts(prefix) {
            for date in counts.keys() {
                if let Ok(day) = date[8..].parse() {
                    self.calendar.mark_day(day);
                }
            }
        }
        clear(&self.calendar_list);
        let toolbar = gtk::Box::new(Horizontal, 6);
        toolbar.pack_start(&label(&date, "section-title"), true, true, 0);
        let add = icon_button("list-add-symbolic", "Add task on this date", "fa-btn-ghost");
        let weak = Rc::downgrade(self);
        let selected = date.clone();
        add.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.edit_task_for(None, false, Some(selected.clone()));
            }
        });
        toolbar.pack_end(&add, false, false, 0);
        self.calendar_list.pack_start(&toolbar, false, false, 0);
        let tasks = self.store.borrow().calendar_tasks(&date);
        match tasks {
            Ok(tasks) => {
                if tasks.is_empty() {
                    self.calendar_list.pack_start(
                        &label("No tasks on this date", "hud-step"),
                        false,
                        false,
                        12,
                    );
                }
                for task in tasks {
                    self.calendar_list.pack_start(
                        &self.task_row(&task, None, usize::MAX),
                        false,
                        false,
                        0,
                    );
                }
            }
            Err(error) => self.fail(error),
        }
        self.calendar_list.show_all();
    }
    fn quick_menu(self: &Rc<Self>, event: &gdk::EventButton) {
        let menu = gtk::Menu::new();
        menu.set_reserve_toggle_size(false);
        for (title, action) in [
            ("Add task", 0),
            ("Tasks", 1),
            ("Calendar", 2),
            ("Activity", 3),
            ("Settings", 5),
            ("Quit Anchor", 6),
        ] {
            let item = gtk::MenuItem::with_label(title);
            let weak = Rc::downgrade(self);
            item.connect_activate(move |_| {
                if let Some(v) = weak.upgrade() {
                    match action {
                        0 => v.capture(),
                        1 => v.show_queue(),
                        2 => v.show_calendar(),
                        3 => {
                            v.show_queue();
                            v.notebook.set_current_page(Some(3));
                        }
                        4 => v.choose_pet(),
                        5 => {
                            v.show_queue();
                            v.notebook.set_current_page(Some(5));
                        }
                        _ => {
                            v.shutdown();
                            v.app.quit();
                        }
                    }
                }
            });
            menu.append(&item);
        }
        menu.show_all();
        menu.popup_at_pointer(Some(event));
    }

    fn toggle_activity(self: &Rc<Self>) {
        if self.minimized.get() {
            self.set_minimized(false);
            if self.expanded.get() {
                return;
            }
        }
        self.close_card();
        self.add_entry.set_text("");
        self.add_entry.hide();
        self.expanded.set(!self.expanded.get());
        if self.expanded.get() {
            self.controls_open.set(true);
            self.sync_companion_layout();
        }
        self.refresh_pet_cards();
        self.refresh_task_preview();
    }
    // Header badge plus the Activity body: Needs you, Failed, Working, Done.
    fn refresh_pet_cards(self: &Rc<Self>) {
        clear(&self.pet_cards);
        let now = sessions::now();
        let list = self.sessions.borrow().clone();
        let stale = |s: &Session| {
            s.status == "running" && s.observed > 0 && now.saturating_sub(s.observed) > 600
        };
        let need = self.need_count();
        let working = list.iter().any(|s| s.status == "running" && !stale(s));
        self.activity_badge.set_text(&need.to_string());
        self.activity_badge.set_visible(need > 0);
        self.activity_marker.set_visible(need == 0 && working);
        let tip = if need > 0 {
            format!("Activity · {need} need you · Ctrl+2")
        } else {
            "Activity · Ctrl+2".into()
        };
        self.activity.set_tooltip_text(Some(&tip));
        if let Some(accessible) = self.activity.accessible() {
            gtk::atk::prelude::AtkObjectExt::set_name(&accessible, &tip);
        }
        self.pet_dot.set_visible(need > 0);
        Self::disclosure_state(&self.activity, self.expanded.get());
        self.pet_cards.set_visible(self.expanded.get());
        if !self.expanded.get() {
            self.fit_body();
            return;
        }
        let mut running = list
            .iter()
            .filter(|s| s.status == "running")
            .collect::<Vec<_>>();
        running.sort_by_key(|s| stale(s));
        let groups = [
            (
                "Needs you",
                list.iter()
                    .filter(|s| s.status == "waiting")
                    .collect::<Vec<_>>(),
            ),
            (
                "Failed",
                list.iter().filter(|s| s.status == "error").collect(),
            ),
            ("Working", running),
            (
                "Done",
                list.iter()
                    .filter(|s| !matches!(s.status.as_str(), "waiting" | "error" | "running"))
                    .collect(),
            ),
        ];
        for (name, items) in groups {
            if items.is_empty() {
                continue;
            }
            if name == "Done" {
                let open = self.agents_done_open.get();
                let group = button(
                    &format!("{} Done · {}", if open { "▾" } else { "▸" }, items.len()),
                    "group-toggle",
                );
                group.set_halign(gtk::Align::Start);
                let weak = Rc::downgrade(self);
                group.connect_clicked(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.agents_done_open.set(!v.agents_done_open.get());
                        v.refresh_pet_cards();
                    }
                });
                self.pet_cards.pack_start(&group, false, false, 0);
                if !open {
                    continue;
                }
            } else {
                self.pet_cards
                    .pack_start(&label(name, "group-label"), false, false, 0);
            }
            for session in items.into_iter().take(20) {
                self.pet_cards.pack_start(
                    &self.activity_row(session, stale(session), now),
                    false,
                    false,
                    0,
                );
            }
        }
        if list.is_empty() {
            self.pet_cards
                .pack_start(&label("No agent activity", "empty-line"), false, false, 0);
        }
        for child in self.pet_cards.children() {
            child.show_all();
        }
        self.fit_body();
    }
    fn activity_row(self: &Rc<Self>, session: &Session, stale: bool, now: u64) -> gtk::Widget {
        let open = self.peek.borrow().as_deref() == Some(session.id.as_str());
        let row = gtk::Button::new();
        class(&row, "activity-row");
        row.set_relief(gtk::ReliefStyle::None);
        let content = gtk::Box::new(Horizontal, 8);
        let marker = self.working_marker(if stale { "stale" } else { &session.status });
        marker.set_valign(gtk::Align::Start);
        content.pack_start(&marker, false, false, 0);
        let text = gtk::Box::new(Vertical, 0);
        let name = label(&session.title, "activity-name");
        text.pack_start(&name, false, false, 0);
        let line = if session.action.is_empty() {
            session.detail()
        } else {
            session.action.clone()
        };
        text.pack_start(&label(&line, "activity-line"), false, false, 0);
        content.pack_start(&text, true, true, 0);
        let when = hint(&age(session.observed, now), "activity-age");
        when.set_valign(gtk::Align::Start);
        content.pack_start(&when, false, false, 0);
        row.add(&content);
        row.set_tooltip_text(Some(&format!("{} · {}", session.source, session.title)));
        let id = session.id.clone();
        let weak = Rc::downgrade(self);
        row.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                let next = (v.peek.borrow().as_deref() != Some(id.as_str())).then(|| id.clone());
                *v.peek.borrow_mut() = next;
                v.refresh_pet_cards();
            }
        });
        if !open {
            return row.upcast();
        }
        let item = gtk::Box::new(Vertical, 0);
        item.pack_start(&row, false, false, 0);
        let peek = gtk::Box::new(Vertical, 8);
        class(&peek, "peek");
        let detail = label(
            &format!(
                "{}{}",
                session.detail(),
                if stale {
                    " · no update for 10 min"
                } else {
                    ""
                }
            ),
            "peek-text",
        );
        detail.set_line_wrap(true);
        detail.set_line_wrap_mode(pango::WrapMode::WordChar);
        detail.set_ellipsize(pango::EllipsizeMode::None);
        detail.set_max_width_chars(30);
        detail.set_selectable(true);
        peek.pack_start(&detail, false, false, 0);
        if session.source == "BB" {
            let open = button("Open in bb", "fa-btn");
            open.set_halign(gtk::Align::Start);
            let id = session.id.clone();
            open.connect_clicked(move |_| open_thread(&id));
            peek.pack_start(&open, false, false, 0);
        }
        item.pack_start(&peek, false, false, 0);
        item.upcast()
    }
    fn refresh_agents(&self) {
        clear(&self.agents_box);
        let filter = self.filter.active_id().unwrap_or_else(|| "all".into());
        let items = self.sessions.borrow();
        let query = self.search.text().to_lowercase();
        let status = self
            .status_filter
            .active_id()
            .unwrap_or_else(|| "all".into());
        for session in items
            .iter()
            .filter(|s| {
                (filter == "all"
                    || (filter == "running" && s.status == "running")
                    || filter == s.source)
                    && (status == "all" || status == s.status)
                    && format!("{} {}", s.title, s.action)
                        .to_lowercase()
                        .contains(&query)
            })
            .take(100)
        {
            let action = session.detail();
            self.agents_box.pack_start(
                &self.card(
                    &session.title,
                    &action,
                    session.status.as_str(),
                    (session.source == "BB").then(|| session.id.clone()),
                    &session.source,
                ),
                false,
                false,
                0,
            );
        }
        if self.agents_box.children().is_empty() {
            self.agents_box.pack_start(
                &label(
                    if items.is_empty() {
                        "No recent activity"
                    } else {
                        "No matching threads"
                    },
                    "hud-step",
                ),
                false,
                false,
                0,
            );
        }
        self.agents_box.show_all();
    }
    fn update_timer_label(&self) {
        let date = chrono::Local::now().format("%a, %d %b").to_string();
        if self.date_label.text().as_str() != date {
            self.date_label.set_text(&date);
        }
        self.banner.set_visible(!self.banner.text().is_empty());
        let total = self.store.borrow().number("timebox_minutes", 25) * 60;
        let timer = self.timer.borrow();
        let text = format!("{:02}:{:02}", timer.remaining / 60, timer.remaining % 60);
        if self.time.text().as_str() != text {
            self.time.set_text(&text);
        }
        self.progress
            .set_fraction(timer.remaining as f64 / total.max(timer.remaining).max(1) as f64);
        let tip = if timer.running {
            "Pause focus"
        } else if timer.remaining < total {
            "Resume focus"
        } else {
            "Start focus"
        };
        if self.toggle.tooltip_text().as_deref() != Some(tip) {
            self.toggle.set_tooltip_text(Some(tip));
            if let Some(accessible) = self.toggle.accessible() {
                gtk::atk::prelude::AtkObjectExt::set_name(&accessible, tip);
            }
            self.toggle.set_image(Some(&gtk::Image::from_icon_name(
                Some(if timer.running {
                    "media-playback-pause-symbolic"
                } else {
                    "media-playback-start-symbolic"
                }),
                gtk::IconSize::Menu,
            )));
        }
        let pet_time = timer.running && self.compact_pet();
        self.pet_time.set_visible(pet_time);
        if pet_time && self.pet_time.text().as_str() != text {
            self.pet_time.set_text(&text);
        }
        self.ongoing.set_visible(
            timer.active.is_some() && self.mode.active_id().as_deref() != Some("tasks"),
        );
        let status = format!(
            "{} · {text}",
            if timer.running {
                "In progress"
            } else {
                "Ready"
            }
        );
        if self.ongoing.text().as_str() != status {
            self.ongoing.set_text(&status);
        }
    }
    fn toggle_timer(&self) {
        if !self.is_focus_mode() {
            return;
        }
        let mut timer = self.timer.borrow_mut();
        if timer.active.is_none() {
            return;
        }
        timer.running = !timer.running;
        timer.last = Instant::now();
        if timer.remaining == 0 {
            timer.remaining = self.store.borrow().number("timebox_minutes", 25) * 60;
        }
        if timer.running
            && let Some(window) = desktop::active().filter(|w| {
                !w.class.to_lowercase().contains("focus-anchor")
                    && !w.class.to_lowercase().contains("achor")
            })
            && let Some(id) = timer.active
            && let Err(e) = self
                .store
                .borrow()
                .work_window(id, window.id, &window.title)
        {
            self.fail(e);
        }
        drop(timer);
        self.update_timer_label();
    }
    fn return_work(&self) {
        let task = self.store.borrow().active().ok().flatten();
        if let Some(task) = task {
            if let Some(id) = task.window_id {
                if let Err(e) = desktop::activate(id as u32) {
                    self.fail(e);
                } else {
                    self.banner
                        .set_text(&format!("Back to: {}", task.window_title));
                }
            } else {
                self.fail("Start the timer from your work window first");
            }
        }
        self.detour_guard.borrow_mut().reset_detour();
        self.overlay.hide();
    }
    fn guard(self: &Rc<Self>) {
        if !self.is_focus_mode() {
            self.detour_guard.borrow_mut().reset_detour();
            self.overlay.hide();
            return;
        }
        self.guard_window(desktop::active(), self.started.elapsed().as_secs_f64());
    }
    fn guard_window(&self, window: Option<desktop::WindowInfo>, now: f64) {
        use focus_anchor_core::{GuardConfig, GuardState, WindowInfo};
        let config = {
            let store = self.store.borrow();
            GuardConfig {
                enabled: store.setting("guard_enabled") == "1",
                chat_detour_seconds: store.number("chat_detour_seconds", 120) as i64,
                entertainment_detour_seconds: store.number("entertainment_detour_seconds", 20)
                    as i64,
                chat_keywords: store
                    .setting("chat_keywords")
                    .split(',')
                    .map(|word| word.trim().to_lowercase())
                    .filter(|word| !word.is_empty())
                    .collect(),
                entertainment_keywords: store
                    .setting("entertainment_keywords")
                    .split(',')
                    .map(|word| word.trim().to_lowercase())
                    .filter(|word| !word.is_empty())
                    .collect(),
            }
        };
        let active =
            window.map(|window| WindowInfo::new(window.id as i64, &window.class, &window.title));
        let readable = active.is_some();
        let own = active.as_ref().is_some_and(|window| {
            let class = window.wm_class.to_lowercase();
            class.contains("focus-anchor") || class.contains("achor")
        });
        let enabled = config.enabled;
        let running = self.timer.borrow().running;
        let result = {
            let mut guard = self.detour_guard.borrow_mut();
            guard.update_config(config);
            guard.tick(now, active, own, self.timer.borrow().running)
        };
        if result.work_window_changed
            && let Some(window) = &result.window
            && let Some(id) = self.timer.borrow().active
            && let Err(error) =
                self.store
                    .borrow()
                    .work_window(id, window.window_id as u32, &window.title)
        {
            self.fail(error);
        }
        match result.state {
            GuardState::TriggerOverlay => {
                self.guard_status.set_text("Return to your task");
                self.show_detour(if result.category == "chat" {
                    "Chat grace period ended."
                } else {
                    "Distraction grace period ended."
                });
            }
            GuardState::Detour => {
                let seconds = result.remaining_seconds.max(0);
                self.guard_status.set_text(&format!(
                    "{} · {:02}:{:02} left",
                    if result.category == "chat" {
                        "Chat"
                    } else {
                        "Distraction"
                    },
                    seconds / 60,
                    seconds % 60
                ));
            }
            GuardState::Work => {
                self.overlay.hide();
                self.guard_status.set_text(if !enabled {
                    "Guard off"
                } else if running {
                    "Guard active"
                } else {
                    "Guard paused"
                });
            }
            GuardState::Snoozed => {
                self.overlay.hide();
                self.guard_status.set_text(&format!(
                    "Snoozed · {:02}:{:02}",
                    result.remaining_seconds / 60,
                    result.remaining_seconds % 60
                ));
            }
            GuardState::Idle => {
                if !enabled || !running || !readable {
                    self.overlay.hide();
                    self.guard_status.set_text(if !enabled {
                        "Guard off"
                    } else if !running {
                        "Guard paused"
                    } else {
                        "Cannot read active window"
                    });
                }
            }
        }
        let warning = matches!(
            result.state,
            GuardState::Detour | GuardState::TriggerOverlay
        ) || (!readable && enabled && running);
        self.guard_row
            .set_visible(self.is_focus_mode() && (warning || result.state == GuardState::Snoozed));
        self.back_work.set_visible(matches!(
            result.state,
            GuardState::Detour | GuardState::TriggerOverlay
        ));
        if warning {
            class(&self.guard_status, "guard-warning");
        } else {
            self.guard_status
                .style_context()
                .remove_class("guard-warning");
        }
        self.guard_status.set_tooltip_text(Some(if !readable {
            "Window title unavailable. On Wayland, the focused app must expose desktop accessibility. Anchor cannot inspect every app or browser URL."
        } else { "Monitors window/tab titles. Chat: 2 min; distractions: 20 sec by default. Keywords and grace periods are in Settings." }));
    }
    fn show_detour(&self, reason: &str) {
        self.overlay_message
            .set_text(&format!("{}\n{reason}", self.title.text()));
        self.overlay.show_all();
        self.overlay.present();
    }
    fn snooze_guard(&self) {
        self.detour_guard
            .borrow_mut()
            .snooze(self.started.elapsed().as_secs_f64(), 120);
        self.overlay.hide();
        self.guard_status.set_text("Snoozed · 02:00");
    }
    // Complete immediately; the toast offers Add note and Undo.
    fn complete_task(self: &Rc<Self>, id: i64) {
        if self.open_card.get() == Some(id) {
            self.save_card();
            self.open_card.set(None);
            self.card.borrow_mut().take();
        }
        let snapshot = {
            let store = self.store.borrow();
            store.get(id).ok().flatten().map(|task| {
                let timer = self.timer.borrow();
                (
                    task.title.clone(),
                    Undo {
                        id,
                        bucket: task.bucket,
                        position: task.position,
                        was_active: timer.active == Some(id),
                        remaining: timer.remaining,
                        running: timer.running,
                        progress: store.setting("task_in_progress"),
                        deleted: false,
                    },
                )
            })
        };
        let restore = {
            let store = self.store.borrow();
            store
                .active()
                .ok()
                .flatten()
                .is_some_and(|task| task.id == id)
                && store
                    .conn
                    .query_row("SELECT COUNT(*) FROM interrupt_stack", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap_or(0)
                    > 0
        };
        let result = self.store.borrow_mut().complete(id);
        match result {
            Ok(()) => {
                self.pet_motion
                    .borrow_mut()
                    .completed(self.started.elapsed().as_secs_f64());
                self.refresh();
                if restore && self.mode.active_id().as_deref() != Some("tasks") {
                    self.return_work();
                }
                if let Some((title, undo)) = snapshot {
                    *self.undo.borrow_mut() = Some(undo);
                    self.toast_task.set(Some(id));
                    self.toast_note_button.show();
                    self.show_toast(&format!("Done · {title}"), true, 7);
                }
            }
            Err(error) => self.fail(error),
        }
    }

    // Delete without a dialog; the toast's Undo restores the task, notes, and subtasks.
    fn delete_task(self: &Rc<Self>, id: i64) {
        if self.open_card.get() == Some(id) {
            self.save_card();
            self.open_card.set(None);
            self.card.borrow_mut().take();
        }
        let Some(task) = self.store.borrow().get(id).ok().flatten() else {
            return;
        };
        let undo = {
            let timer = self.timer.borrow();
            Undo {
                id,
                bucket: task.bucket.clone(),
                position: task.position,
                was_active: timer.active == Some(id),
                remaining: timer.remaining,
                running: timer.running,
                progress: self.store.borrow().setting("task_in_progress"),
                deleted: true,
            }
        };
        let result = self.store.borrow_mut().trash(id);
        match result {
            Ok(()) => {
                self.refresh();
                *self.undo.borrow_mut() = Some(undo);
                self.toast_task.set(None);
                self.toast_note_button.hide();
                self.show_toast(&format!("Deleted · {}", task.title), true, 7);
            }
            Err(error) => self.fail(error),
        }
    }

    fn timebox_finished(self: &Rc<Self>) {
        let Some(task) = self.store.borrow().active().ok().flatten() else {
            return;
        };
        let dialog = gtk::Dialog::with_buttons(
            Some("Timebox finished"),
            Some(&self.pet),
            gtk::DialogFlags::MODAL,
            &[
                ("Pause", gtk::ResponseType::Cancel),
                ("Next task", gtk::ResponseType::Other(1)),
                ("Continue 15 min", gtk::ResponseType::Accept),
            ],
        );
        dialog.set_default_size(420, 180);
        dialog.content_area().set_border_width(16);
        dialog.content_area().set_spacing(10);
        dialog
            .content_area()
            .pack_start(&label(&task.title, "section-title"), false, false, 0);
        let step = gtk::Entry::new();
        step.set_placeholder_text(Some("Leave a next step"));
        step.set_text(&task.next_step);
        dialog.content_area().pack_start(&step, false, false, 0);
        if let Some(button) = dialog.widget_for_response(gtk::ResponseType::Accept) {
            class(&button, "fa-btn-primary");
        }
        let weak = Rc::downgrade(self);
        dialog.connect_response(move |dialog, response| {
            if let Some(view) = weak.upgrade() {
                let current = view.timer.borrow().active;
                if current != Some(task.id) {
                    dispose(dialog.clone());
                    return;
                }
                if response == gtk::ResponseType::Accept || response == gtk::ResponseType::Other(1)
                {
                    let result = view.store.borrow().edit(
                        task.id,
                        &task.title,
                        &task.kind,
                        &step.text(),
                        &task.description,
                        &task.due_time,
                    );
                    if let Err(error) = result {
                        view.fail(error);
                    }
                    if response == gtk::ResponseType::Accept {
                        let mut timer = view.timer.borrow_mut();
                        timer.remaining = 15 * 60;
                        timer.running = true;
                        timer.last = Instant::now();
                        drop(timer);
                        view.banner.set_text("");
                        view.refresh();
                    } else {
                        view.rotate();
                    }
                }
            }
            dispose(dialog.clone());
        });
        dialog.show_all();
        dialog.present();
    }

    fn disclosure_state(button: &gtk::Button, expanded: bool) {
        if expanded {
            class(button, "selected");
        } else {
            button.style_context().remove_class("selected");
        }
        if let Some(toggle) = button.downcast_ref::<gtk::ToggleButton>() {
            toggle.set_active(expanded);
        }
    }
    fn working_marker(&self, status: &str) -> gtk::Label {
        let (text, name) = match status {
            "running" => ("[>]", "Working"),
            "waiting" => ("[?]", "Needs input"),
            "error" => ("[!]", "Failed"),
            "idle" => ("[✓]", "Done"),
            "stale" => ("[~]", "Stale · no update for 10 min"),
            _ => ("[-]", "Inactive"),
        };
        let marker = label(text, "state-marker");
        marker.set_width_chars(5);
        marker.set_max_width_chars(5);
        marker.set_tooltip_text(Some(name));
        class(&marker, &format!("status-{status}"));
        if let Some(accessible) = marker.accessible() {
            gtk::atk::prelude::AtkObjectExt::set_name(&accessible, name);
        }
        if status == "running" {
            self.working_markers.borrow_mut().push(marker.downgrade());
        }
        marker
    }
    fn working_motion_enabled(&self) -> bool {
        self.activity_motion.get()
            && gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations())
    }
    // Only one visible marker animates: the first Activity row, else the header.
    fn update_working_markers(&self, frame: usize) {
        let frames = ["[>  ]", "[ > ]", "[  >]", "[ < ]"];
        let enabled = self.working_motion_enabled();
        let mut primary = false;
        let mut step = |marker: &gtk::Label| {
            let text = if enabled && !primary && marker.is_drawable() {
                primary = true;
                frames[frame % frames.len()]
            } else {
                "[>]"
            };
            if marker.text().as_str() != text {
                marker.set_text(text);
            }
        };
        self.working_markers.borrow_mut().retain(|weak| {
            let Some(marker) = weak.upgrade() else {
                return false;
            };
            step(&marker);
            true
        });
        step(&self.activity_marker);
    }
    fn tick_interval(&self) -> Duration {
        let visible_work = self.activity_marker.is_drawable()
            || self
                .working_markers
                .borrow()
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .any(|marker| marker.is_drawable());
        Duration::from_millis(if visible_work && self.working_motion_enabled() {
            320
        } else {
            1000
        })
    }
    fn schedule_tick(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(self.tick_interval(), move || {
            if let Some(view) = weak.upgrade() {
                view.tick();
                view.schedule_tick();
            }
        });
    }
    fn tick(self: &Rc<Self>) {
        let mut next = None;
        while let Ok(value) = self.receiver.borrow_mut().try_recv() {
            next = Some(value);
        }
        if let Some(value) = next {
            if !sessions::same_display(&self.sessions.borrow(), &value) {
                let titles = value
                    .iter()
                    .filter(|s| s.source == "BB")
                    .map(|s| (s.id.clone(), s.title.clone()))
                    .collect::<Vec<_>>();
                if let Err(e) = self.store.borrow().sync_titles(&titles) {
                    self.fail(e);
                }
                *self.sessions.borrow_mut() = value;
                self.refresh_agents();
                self.refresh_pet_cards();
            } else {
                *self.sessions.borrow_mut() = value;
            }
        }
        self.update_working_markers((self.started.elapsed().as_millis() / 320) as usize);
        let finished = self.timer.borrow_mut().advance(Instant::now());
        if finished {
            self.banner
                .set_text("Timebox finished. Take a break or continue.");
            self.timebox_finished();
        }
        self.update_timer_label();
        let state = self.pet_motion.borrow_mut().update(
            &self.sessions.borrow(),
            self.timer.borrow().running
                || (!self.is_focus_mode() && self.progress_id.get().is_some()),
            self.started.elapsed().as_secs_f64(),
        );
        let row = state.row();
        if let Some(animation) = self.animation.borrow_mut().as_mut() {
            let changed = row != animation.last_row;
            if changed {
                animation.index = 0;
                animation.last_row = row;
                animation.last_frame = Instant::now();
            } else if self.prefs.borrow()["animate"] != false
                && animation.last_frame.elapsed().as_millis()
                    >= state.frame_ms(animation.index, animation.sprite.frame_count(row)) as u128
            {
                animation.last_frame += Duration::from_millis(
                    state.frame_ms(animation.index, animation.sprite.frame_count(row)),
                );
                animation.index = (animation.index + 1) % animation.sprite.frame_count(row);
                if animation.last_frame.elapsed() > Duration::from_millis(500) {
                    animation.last_frame = Instant::now();
                }
            }
            let frame = animation.sprite.frame(row, animation.index);
            if self.image.pixbuf().as_ref() != Some(frame) {
                self.image.set_from_pixbuf(Some(frame));
            }
            if changed {
                self.image.set_tooltip_text(Some(&format!(
                    "{} · drag to move · click for actions",
                    state.label()
                )));
            }
        }
        if self.last_housekeeping.get().elapsed() >= Duration::from_secs(1) {
            self.last_housekeeping.set(Instant::now());
            self.guard();
            self.persist();
        }
    }
    fn restore_positions(&self) {
        if let Some(display) = gdk::Display::default() {
            let prefs = self.prefs.borrow();
            let saved = prefs["x"]
                .as_i64()
                .zip(prefs["y"].as_i64())
                .map(|(x, y)| (x as i32, y as i32));
            let monitor = saved
                .and_then(|(x, y)| display.monitor_at_point(x, y))
                .or_else(|| display.primary_monitor())
                .or_else(|| display.monitor(0));
            if let Some(monitor) = monitor {
                let area = monitor.workarea();
                let width = self.pet.size().0.max(252);
                let height = self.pet.size().1.max(100);
                let (x, y) = saved.unwrap_or((
                    area.x() + area.width() - width - 20,
                    area.y() + area.height() - height - 20,
                ));
                self.pet.move_(
                    x.clamp(area.x(), (area.x() + area.width() - width).max(area.x())),
                    y.clamp(area.y(), (area.y() + area.height() - height).max(area.y())),
                );
            }
        }
    }
    pub fn persist(&self) {
        let (x, y) = self.pet.position();
        let mut prefs = self.prefs.borrow_mut();
        prefs["x"] = json!(x);
        prefs["y"] = json!(y);
        let encoded = prefs.to_string();
        if *self.saved.borrow() == encoded {
            return;
        }
        let path = config_path();
        let result = (|| -> Result<()> {
            fs::create_dir_all(path.parent().ok_or("Invalid config path")?)?;
            let tmp = path.with_extension("tmp");
            fs::write(&tmp, &encoded)?;
            fs::rename(tmp, path)?;
            Ok(())
        })();
        match result {
            Ok(()) => *self.saved.borrow_mut() = encoded,
            Err(e) => self.fail(e),
        }
    }
    pub fn shutdown(&self) {
        self.overlay.hide();
        self.stop.store(true, Ordering::Relaxed);
        self.persist();
    }
    pub fn command(self: &Rc<Self>, command: &str) {
        match command {
            "QUIT" => {
                self.shutdown();
                self.app.quit();
            }
            "QUEUE" => self.show_queue(),
            "CALENDAR" => self.show_calendar(),
            "CAPTURE" => self.capture(),
            "SELA" => self.interrupt(),
            "PETS" => {
                self.show_queue();
                self.notebook.set_current_page(Some(5));
            }
            "AGENTS" => {
                self.show_queue();
                self.notebook.set_current_page(Some(3));
            }
            _ => {
                if self.no_pet {
                    self.show_queue();
                } else {
                    self.hidden.set(false);
                    self.pet.show();
                }
            }
        }
    }
    pub fn self_test(self: &Rc<Self>, dir: &Path) {
        fn settle(ms: u64) {
            let loop_ = glib::MainLoop::new(None, false);
            let stop = loop_.clone();
            glib::timeout_add_local_once(Duration::from_millis(ms), move || stop.quit());
            loop_.run();
        }
        fn walk(widget: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
            out.push(widget.clone());
            if let Some(container) = widget.downcast_ref::<gtk::Container>() {
                for child in container.children() {
                    walk(&child, out);
                }
            }
        }
        fn widgets(widget: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
            let mut out = vec![];
            walk(widget.upcast_ref(), &mut out);
            out
        }
        fn with_class(widget: &impl IsA<gtk::Widget>, name: &str) -> Vec<gtk::Widget> {
            widgets(widget)
                .into_iter()
                .filter(|w| w.style_context().has_class(name))
                .collect()
        }
        fn quick_button(widget: &impl IsA<gtk::Widget>, name: &str) -> Option<gtk::Button> {
            widgets(widget)
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Button>().ok())
                .find(|b| {
                    b.label().as_deref() == Some(name) || b.tooltip_text().as_deref() == Some(name)
                })
        }
        fn texts(widget: &impl IsA<gtk::Widget>) -> Vec<String> {
            widgets(widget)
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Label>().ok())
                .map(|l| l.text().to_string())
                .collect()
        }
        // Row parts for one task in the compact list: (checkbox, title button).
        fn task_parts(view: &View, title: &str) -> Option<(gtk::CheckButton, gtk::Button)> {
            with_class(&view.task_preview, "task-line")
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Box>().ok())
                .find_map(|row| {
                    let open = with_class(&row, "task-title-open")
                        .into_iter()
                        .find(|open| texts(open).iter().any(|t| t == title))?
                        .downcast()
                        .ok()?;
                    let check = row.children().first()?.clone().downcast().ok()?;
                    Some((check, open))
                })
        }
        fn dialog_open() -> bool {
            gtk::Window::list_toplevels()
                .into_iter()
                .any(|w| w.is::<gtk::Dialog>() && w.is_visible())
        }
        fn escape(view: &Rc<View>) {
            view.navigation_key(
                gdk::keys::constants::Escape,
                gdk::ModifierType::empty(),
                false,
            );
        }
        fn find_width(widget: &gtk::Widget) -> Option<gtk::SpinButton> {
            widgets(widget)
                .into_iter()
                .find_map(|w| w.downcast::<gtk::SpinButton>().ok())
        }
        // Exercise modal construction and saving without touching the normal profile.
        fn answer(accept: bool, title: Option<&str>) {
            let title = title.map(str::to_owned);
            glib::timeout_add_local_once(Duration::from_millis(100), move || {
                for window in gtk::Window::list_toplevels() {
                    if let Ok(dialog) = window.downcast::<gtk::Dialog>() {
                        if let Some(title) = &title {
                            for widget in widgets(&dialog.content_area()) {
                                if let Some(entry) = widget.downcast_ref::<gtk::Entry>()
                                    && entry.widget_name() == "task-title-input"
                                {
                                    entry.set_text(title);
                                }
                            }
                        }
                        dialog.response(if accept {
                            gtk::ResponseType::Accept
                        } else {
                            gtk::ResponseType::Cancel
                        });
                    }
                }
            });
        }
        fn tab(view: &View, name: &str) -> Option<gtk::Button> {
            view.list_bar
                .children()
                .into_iter()
                .find(|w| w.widget_name() == format!("tab-{name}"))?
                .downcast()
                .ok()
        }
        fn has(widget: &impl IsA<gtk::Widget>, name: &str) -> bool {
            widget.style_context().has_class(name)
        }
        fn ids(view: &View, bucket: &str) -> Vec<i64> {
            view.store
                .borrow()
                .list(bucket)
                .unwrap_or_default()
                .iter()
                .map(|t| t.id)
                .collect()
        }
        fn shown(view: &View) -> Vec<i64> {
            view.shown.borrow().iter().map(|(id, _, _)| *id).collect()
        }
        fn bucket(view: &View, id: i64) -> Option<String> {
            view.store.borrow().get(id).ok().flatten().map(|t| t.bucket)
        }
        fn key(view: &Rc<View>, key: gdk::keys::Key, alt: bool) {
            view.navigation_key(
                key,
                if alt {
                    gdk::ModifierType::MOD1_MASK
                } else {
                    gdk::ModifierType::empty()
                },
                false,
            );
        }
        // Feed a pointer event through GTK's normal dispatch, addressed to the
        // widget's own input window, without moving the real pointer.
        fn pointer(widget: &gtk::Widget, kind: gdk::EventType, x: f64, y: f64) {
            use gtk::glib::translate::{IntoGlib, ToGlibPtr, ToGlibPtrMut};
            let Some(parent) = widget.window() else {
                return;
            };
            let input = parent
                .children()
                .into_iter()
                .find(|w| unsafe {
                    let mut data = std::ptr::null_mut();
                    gdk::ffi::gdk_window_get_user_data(w.to_glib_none().0, &mut data);
                    data == widget.as_ptr().cast()
                })
                .unwrap_or(parent);
            let (_, ox, oy) = input.origin();
            let (rx, ry) = (f64::from(ox) + x, f64::from(oy) + y);
            let held = if kind == gdk::EventType::ButtonPress {
                gdk::ModifierType::empty()
            } else {
                gdk::ModifierType::BUTTON1_MASK
            };
            let mut event = gdk::Event::new(kind);
            let device = widget
                .display()
                .default_seat()
                .and_then(|seat| seat.pointer());
            unsafe {
                let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
                if kind == gdk::EventType::MotionNotify {
                    let motion = &mut (*raw).motion;
                    motion.window = input.to_glib_full();
                    (motion.x, motion.y, motion.x_root, motion.y_root) = (x, y, rx, ry);
                    motion.state = held.into_glib();
                } else {
                    let button = &mut (*raw).button;
                    button.window = input.to_glib_full();
                    (button.x, button.y, button.x_root, button.y_root) = (x, y, rx, ry);
                    button.state = held.into_glib();
                    button.button = 1;
                }
                if let Some(device) = &device {
                    gdk::ffi::gdk_event_set_device(raw, device.to_glib_none().0);
                    gdk::ffi::gdk_event_set_source_device(raw, device.to_glib_none().0);
                }
            }
            gtk::main_do_event(&mut event);
        }
        fn menu_item(menu: &gtk::Menu, name: &str) -> Option<gtk::MenuItem> {
            menu.children()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::MenuItem>().ok())
                .find(|item| item.label().as_deref() == Some(name))
        }
        fn notes_view(widget: &gtk::Widget) -> Option<gtk::TextView> {
            widgets(widget)
                .into_iter()
                .find_map(|w| w.downcast::<gtk::TextView>().ok())
        }
        self.stop.store(true, Ordering::Relaxed);
        let result = (|| -> Result<()> {
            let mut store = self.store.borrow_mut();
            let id = store.add(
                "Native Rust task",
                "major",
                "today",
                "Next step",
                "Description",
                "",
                false,
            )?;
            store.add_subtask(id, "Check native task management")?;
            store.link(id, "thr_fixture", "BB fixture")?;
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("Smoke setup: {e}");
            std::process::exit(1);
        }
        self.mode.set_active_id(Some("focus"));
        self.refresh();
        self.show_queue();
        let session =
            |id: &str, source: &str, title: &str, status: &str, action: &str, age: u64| Session {
                id: id.into(),
                source: source.into(),
                title: title.into(),
                status: status.into(),
                action: action.into(),
                observed: sessions::now().saturating_sub(age),
            };
        *self.sessions.borrow_mut() = vec![
            session(
                "thr_fixture",
                "BB",
                "BB running task",
                "running",
                "Checking native UI",
                0,
            ),
            session(
                "claude:fixture",
                "Claude",
                "Claude session",
                "running",
                "Read",
                0,
            ),
        ];
        self.refresh_agents();
        self.refresh_pet_cards();
        let fixture = vec![
            session(
                "thr_wait",
                "BB",
                "Anchor · GTK panel",
                "waiting",
                "Keep GTK3, or move to GTK4? The newer runtime is not on Debian 12 yet.",
                120,
            ),
            session(
                "codex:fail",
                "Codex",
                "Genbu CI",
                "error",
                "cargo test: 2 tests failed",
                540,
            ),
            session(
                "claude:stale",
                "Claude",
                "Quiet Claude session",
                "running",
                "Read",
                900,
            ),
            session(
                "thr_fixture",
                "BB",
                "BB running task",
                "running",
                "Checking native UI",
                60,
            ),
            session(
                "thr_done",
                "BB",
                "UI research",
                "idle",
                "Report saved to Obsidian",
                1200,
            ),
            session(
                "codex:done",
                "Codex",
                "Copernicus export",
                "idle",
                "Export finished",
                3600,
            ),
        ];
        let weak = Rc::downgrade(self);
        let dir = dir.to_owned();
        glib::timeout_add_local_once(Duration::from_secs(2), move || {
            let Some(v) = weak.upgrade() else {
                return;
            };
            let mut checks = vec![
                (
                    "Native task HUD",
                    v.title.text().contains("Native Rust task"),
                ),
                ("Queue pages", v.notebook.n_pages() == 6),
                (
                    "Mode selector is in Settings, outside the companion",
                    v.mode.toplevel().as_ref() == Some(v.queue.upcast_ref()),
                ),
                ("BB, Codex, and Claude icons", crate::icons::available()),
                (
                    "One compact floating window",
                    v.hud == v.pet && v.pet.size().0 <= 460,
                ),
                (
                    "Pet is off by default and the panel shows",
                    v.animation.borrow().is_none()
                        && !v.pet_area.is_visible()
                        && v.panel.is_visible(),
                ),
            ];
            let header = texts(&v.heading);
            checks.push((
                "Header is one row without a brand label or Tasks button",
                !header
                    .iter()
                    .any(|t| t == "Anchor" || t.starts_with("Tasks"))
                    && v.date_label.is_drawable()
                    && v.add_task.is_drawable()
                    && v.activity.is_drawable()
                    && v.heading.allocated_height() <= 44,
            ));
            checks.push((
                "Header badge stays hidden at zero and shows the working marker",
                !v.activity_badge.is_visible() && v.activity_marker.is_visible(),
            ));
            checks.push((
                "Focus strip shows title, time, pause, done, and progress",
                v.strip.is_drawable()
                    && v.time.is_drawable()
                    && v.toggle.is_drawable()
                    && v.done.is_drawable()
                    && v.progress.is_drawable()
                    && v.toggle.label().is_none_or(|l| l.is_empty()),
            ));
            checks.push((
                "Guard status stays hidden until relevant",
                !v.guard_row.is_visible(),
            ));
            checks.push((
                "Tasks is the default body and Activity builds no hidden rows",
                v.task_preview.is_visible()
                    && !v.pet_cards.is_visible()
                    && v.pet_cards.children().is_empty()
                    && texts(&v.list_bar).iter().any(|t| t == "Today 1"),
            ));
            v.activity.emit_clicked();
            checks.push((
                "Activity replaces the task list and keeps the focus strip",
                v.pet_cards.is_visible() && !v.task_preview.is_visible() && v.strip.is_visible(),
            ));
            checks.push((
                "Running rows",
                with_class(&v.pet_cards, "activity-row").len() >= 2,
            ));
            let system = gtk::Settings::default().unwrap();
            let system_motion = system.is_gtk_enable_animations();
            system.set_gtk_enable_animations(true);
            let motion = v.activity_motion.replace(true);
            v.update_working_markers(0);
            let first = v
                .working_markers
                .borrow()
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .find(|marker| marker.is_drawable() && marker.text() == "[>  ]");
            let initial_width = v.pet.size().0;
            v.update_working_markers(1);
            checks.push((
                "Visible working indicator animates without changing width",
                first
                    .as_ref()
                    .is_some_and(|marker| marker.text() == "[ > ]")
                    && v.pet.size().0 == initial_width,
            ));
            v.activity_motion.set(false);
            v.update_working_markers(2);
            checks.push((
                "Turning off animation preserves a static working state",
                first.as_ref().is_some_and(|marker| marker.text() == "[>]")
                    && v.tick_interval() == Duration::from_millis(1000),
            ));
            v.activity_motion.set(true);
            system.set_gtk_enable_animations(false);
            v.update_working_markers(2);
            checks.push((
                "Desktop reduced motion suppresses working animation",
                first.as_ref().is_some_and(|marker| marker.text() == "[>]")
                    && v.tick_interval() == Duration::from_millis(1000),
            ));
            system.set_gtk_enable_animations(system_motion);
            v.activity_motion.set(motion);

            v.sessions.borrow_mut().clear();
            v.refresh_pet_cards();
            settle(200);
            checks.push((
                "Empty Activity uses one compact row",
                v.pet_cards.children().len() == 1 && v.pet_cards.allocated_height() <= 48,
            ));
            let _ = v.screenshot(&dir.join("activity-empty.png"));
            *v.sessions.borrow_mut() = fixture;
            v.refresh_agents();
            v.refresh_pet_cards();
            checks.push((
                "Header badge counts sessions that need input or failed",
                v.activity_badge.is_visible()
                    && v.activity_badge.text() == "2"
                    && !v.activity_marker.is_visible(),
            ));
            let order = v
                .pet_cards
                .children()
                .into_iter()
                .filter_map(|w| {
                    if w.style_context().has_class("group-label") {
                        w.downcast::<gtk::Label>()
                            .ok()
                            .map(|l| l.text().to_string())
                    } else if w.style_context().has_class("group-toggle") {
                        w.downcast::<gtk::Button>()
                            .ok()
                            .and_then(|b| b.label())
                            .map(|l| l.to_string())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            let rows = with_class(&v.pet_cards, "activity-row");
            let last_marker = rows
                .last()
                .and_then(|row| texts(row).into_iter().next())
                .unwrap_or_default();
            checks.push((
                "Activity orders Needs you, Failed, Working, then collapsed Done",
                order == ["Needs you", "Failed", "Working", "▸ Done · 2"]
                    && rows.len() == 4
                    && last_marker == "[~]",
            ));
            if let Some(row) = rows.first().and_then(|w| w.downcast_ref::<gtk::Button>()) {
                row.emit_clicked();
            }
            checks.push((
                "Clicking an activity row opens a peek with Open in bb",
                quick_button(&v.pet_cards, "Open in bb").is_some()
                    && texts(&v.pet_cards)
                        .iter()
                        .any(|t| t.contains("The newer runtime is not on Debian 12 yet")),
            ));
            settle(200);
            let _ = v.screenshot(&dir.join("activity.png"));
            if let Some(group) = quick_button(&v.pet_cards, "▸ Done · 2") {
                group.emit_clicked();
            }
            checks.push((
                "Done group expands on demand",
                with_class(&v.pet_cards, "activity-row").len() == 6,
            ));
            if let Some(group) = quick_button(&v.pet_cards, "▾ Done · 2") {
                group.emit_clicked();
            }
            v.activity.emit_clicked();
            checks.push((
                "Activity toggle returns to Tasks",
                !v.pet_cards.is_visible() && v.task_preview.is_visible(),
            ));
            v.toggle.emit_clicked();
            checks.push(("Timer starts", v.timer.borrow().running));
            v.toggle.emit_clicked();
            checks.push(("Timer pauses", !v.timer.borrow().running));
            v.timebox_finished();
            for window in gtk::Window::list_toplevels() {
                if let Ok(dialog) = window.downcast::<gtk::Dialog>()
                    && dialog.title().as_deref() == Some("Timebox finished")
                {
                    dialog.response(gtk::ResponseType::Accept);
                }
            }
            checks.push((
                "Timebox continues for 15 minutes",
                v.timer.borrow().running && v.timer.borrow().remaining == 15 * 60,
            ));
            v.toggle.emit_clicked();
            let native = v.store.borrow().list("today").unwrap()[0].id;
            if let Some(width) = find_width(v.queue.upcast_ref()) {
                let before = width.value();
                width.set_value(380.0);
                settle(200);
                checks.push((
                    "Panel width setting applies and persists",
                    v.companion.width_request() == 380 && v.prefs.borrow()["width"] == 380,
                ));
                let mut stable = true;
                for size in [280, 320, 440] {
                    width.set_value(f64::from(size));
                    settle(200);
                    stable &= v.pet.size().0 == size;
                    for _ in 0..2 {
                        v.activity.emit_clicked();
                        settle(200);
                        stable &= v.pet.size().0 == size;
                    }
                    v.open_card(native);
                    settle(200);
                    stable &= v.pet.size().0 == size;
                    if size == 280 {
                        let _ = v.screenshot(&dir.join("task-card-280.png"));
                    }
                    v.close_card();
                }
                checks.push((
                    "Tasks, Activity, and the card keep the configured width at 280, 320, 440",
                    stable,
                ));
                width.set_value(before);
            } else {
                checks.push(("Panel width setting applies and persists", false));
            }
            v.navigation_key(
                gdk::keys::constants::_2,
                gdk::ModifierType::CONTROL_MASK,
                false,
            );
            let activity_key = v.expanded.get();
            v.navigation_key(
                gdk::keys::constants::_1,
                gdk::ModifierType::CONTROL_MASK,
                false,
            );
            checks.push((
                "Ctrl+2 opens Activity and Ctrl+1 returns to Tasks",
                activity_key && !v.expanded.get() && v.task_preview.is_visible(),
            ));
            v.navigation_key(
                gdk::keys::constants::_3,
                gdk::ModifierType::CONTROL_MASK,
                false,
            );
            checks.push((
                "Ctrl+3 opens Calendar",
                v.notebook.current_page() == Some(4),
            ));
            v.mode.set_active_id(Some("tasks"));
            v.toggle.emit_clicked();
            checks.push((
                "Task list mode hides the focus strip and rejects timer start",
                !v.strip.is_visible() && !v.timer.borrow().running && !v.is_focus_mode(),
            ));
            checks.push((
                "Task list mode persists",
                v.store.borrow().setting("companion_mode") == "tasks",
            ));
            v.mode.set_active_id(Some("focus"));
            checks.push((
                "Focus mode restores the focus strip",
                v.strip.is_visible() && v.title.is_visible(),
            ));

            let invalid_seen = Rc::new(Cell::new(false));
            let seen = invalid_seen.clone();
            let capture_path = dir.join("capture.png");
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                for window in gtk::Window::list_toplevels() {
                    if let Ok(dialog) = window.downcast::<gtk::Dialog>()
                        && dialog.title().as_deref() == Some("New task")
                    {
                        let _ = capture_widget(&dialog, &capture_path);
                        dialog.response(gtk::ResponseType::Accept);
                    }
                }
            });
            glib::timeout_add_local_once(Duration::from_millis(350), move || {
                for window in gtk::Window::list_toplevels() {
                    if let Ok(dialog) = window.downcast::<gtk::Dialog>()
                        && dialog.title().as_deref() == Some("New task")
                    {
                        seen.set(widgets(&dialog).iter().any(|w| {
                            w.downcast_ref::<gtk::Label>().is_some_and(|l| {
                                l.text() == "Enter a task title to continue." && l.is_visible()
                            })
                        }));
                        dialog.response(gtk::ResponseType::Cancel);
                    }
                }
            });
            v.capture();
            checks.push((
                "Empty task title shows inline feedback and keeps the form open",
                invalid_seen.get(),
            ));
            answer(true, Some("Captured through native dialog"));
            v.capture();
            checks.push((
                "Capture dialog saves",
                v.store.borrow().list("today").is_ok_and(|tasks| {
                    tasks
                        .iter()
                        .any(|t| t.title == "Captured through native dialog")
                }),
            ));
            let id = v.store.borrow().active().unwrap().unwrap().id;
            answer(true, None);
            v.edit_task(Some(id), false);
            answer(false, None);
            v.subtasks(id);
            answer(false, None);
            v.links(id);
            answer(true, None);
            v.done_notes(id);
            let before = v.timer.borrow().active;
            let future = chrono::Local::now().date_naive() + chrono::Duration::days(10);
            let date = future.format("%Y-%m-%d").to_string();
            answer(true, Some("Calendar captured task"));
            v.edit_task_for(None, false, Some(date.clone()));
            let planned = v.store.borrow().calendar_tasks(&date).unwrap();
            checks.push((
                "Calendar capture schedules future work",
                planned.len() == 1 && planned[0].bucket == "inbox",
            ));
            v.calendar.select_month(
                chrono::Datelike::month0(&future),
                chrono::Datelike::year(&future) as u32,
            );
            v.calendar.select_day(chrono::Datelike::day(&future));
            v.refresh_calendar();
            checks.push((
                "Calendar filters the selected date",
                v.calendar_list.children().len() == 2,
            ));
            checks.push((
                "Calendar does not switch the active task",
                v.timer.borrow().active == before,
            ));

            // Inline add: the entry stays open for the next task; Escape closes it.
            v.add_task.emit_clicked();
            let opened = v.add_entry.get_visible() && v.add_entry.is_focus();
            v.add_entry.set_text("Inline added task");
            v.add_entry.emit_activate();
            checks.push((
                "Plus adds tasks inline and keeps the entry open",
                opened
                    && v.store
                        .borrow()
                        .list("today")
                        .is_ok_and(|tasks| tasks.iter().any(|t| t.title == "Inline added task"))
                    && v.add_entry.get_visible()
                    && v.add_entry.text().is_empty()
                    && v.add_entry.is_focus()
                    && !dialog_open(),
            ));
            escape(&v);
            checks.push(("Escape closes the add entry", !v.add_entry.get_visible()));

            // Inline card: edit title, notes, and subtasks without a dialog.
            if let Some((_, open)) = task_parts(&v, "Native Rust task") {
                open.emit_clicked();
            }
            checks.push((
                "Clicking a title opens one inline card without a dialog",
                v.open_card.get() == Some(native)
                    && v.card.borrow().is_some()
                    && with_class(&v.task_preview, "task-card").len() == 1
                    && !dialog_open(),
            ));
            let fields = v
                .card
                .borrow()
                .as_ref()
                .map(|card| (card.title.clone(), card.notes.clone(), card.status.clone()));
            if let Some((title, notes, _)) = &fields {
                title.set_text("Edited inline title");
                notes.set_text("Inline notes");
            }
            settle(600);
            checks.push((
                "Inline card autosaves title and notes to the store",
                v.store.borrow().get(native).unwrap().is_some_and(|task| {
                    task.title == "Edited inline title" && task.description == "Inline notes"
                }) && fields
                    .as_ref()
                    .is_some_and(|(_, _, status)| status.text() == "Saved"),
            ));
            let sub_entry = with_class(&v.task_preview, "card-sub-entry")
                .into_iter()
                .find_map(|w| w.downcast::<gtk::Entry>().ok());
            if let Some(entry) = &sub_entry {
                entry.set_text("Inline subtask");
                entry.emit_activate();
            }
            let sub = with_class(&v.task_preview, "card-sub")
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::CheckButton>().ok())
                .find(|c| c.label().as_deref() == Some("Inline subtask"));
            if let Some(sub) = &sub {
                sub.set_active(true);
            }
            checks.push((
                "Card subtasks add on Enter, keep focus, and toggle in the store",
                v.store.borrow().subtasks(native).is_ok_and(|items| {
                    items
                        .iter()
                        .any(|item| item.title == "Inline subtask" && item.done)
                }) && sub_entry
                    .as_ref()
                    .is_some_and(|entry| entry.is_focus() && entry.text().is_empty()),
            ));
            settle(150);
            let _ = v.screenshot(&dir.join("task-card.png"));
            if let Some((title, _, _)) = &fields {
                title.emit_activate();
            }
            checks.push((
                "Enter in the title closes the card",
                v.open_card.get().is_none()
                    && v.card.borrow().is_none()
                    && with_class(&v.task_preview, "task-card").is_empty(),
            ));
            v.open_card(native);
            escape(&v);
            checks.push((
                "Escape closes the card",
                v.open_card.get().is_none() && v.card.borrow().is_none(),
            ));
            v.open_card(native);
            if let Some(card) = v.card.borrow().as_ref() {
                card.title.set_text("");
            }
            escape(&v);
            checks.push((
                "An empty title reverts to the previous title",
                v.store
                    .borrow()
                    .get(native)
                    .unwrap()
                    .is_some_and(|task| task.title == "Edited inline title"),
            ));
            let other = v
                .store
                .borrow()
                .list("today")
                .unwrap()
                .into_iter()
                .find(|t| t.id != native)
                .map(|t| t.id)
                .unwrap_or(native);
            let other_title = v.store.borrow().get(other).unwrap().unwrap().title;
            v.open_card(native);
            v.open_card(other);
            checks.push((
                "Only one card is open at a time and switching keeps each task's text",
                v.open_card.get() == Some(other)
                    && with_class(&v.task_preview, "task-card").len() == 1
                    && v.store.borrow().get(other).unwrap().unwrap().title == other_title,
            ));
            v.close_card();
            let details_seen = Rc::new(Cell::new(false));
            let seen = details_seen.clone();
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                for window in gtk::Window::list_toplevels() {
                    if let Ok(dialog) = window.downcast::<gtk::Dialog>()
                        && dialog.title().as_deref() == Some("Edit task")
                    {
                        seen.set(true);
                        dialog.response(gtk::ResponseType::Cancel);
                    }
                }
            });
            v.open_card(native);
            if let Some(more) = quick_button(&v.task_preview, "More details…") {
                more.emit_clicked();
            }
            checks.push((
                "More details opens the full editor for schedule and images",
                details_seen.get() && v.open_card.get().is_none(),
            ));

            let image_task = v.store.borrow().list("today").unwrap()[0].id;
            let image_capture = dir.join("task-images.png");
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                for window in gtk::Window::list_toplevels() {
                    if let Ok(dialog) = window.downcast::<gtk::Dialog>()
                        && dialog.title().as_deref() == Some("Edit task")
                    {
                        let image = gtk::gdk_pixbuf::Pixbuf::new(
                            gtk::gdk_pixbuf::Colorspace::Rgb,
                            true,
                            8,
                            16,
                            16,
                        )
                        .unwrap();
                        image.fill(0x2fa7e8ff);
                        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_image(&image);
                        if let Some(notes) = notes_view(dialog.upcast_ref()) {
                            notes.emit_by_name::<()>("paste-clipboard", &[]);
                        }
                        let path = image_capture.clone();
                        glib::timeout_add_local_once(Duration::from_millis(100), move || {
                            let _ = capture_widget(&dialog, &path);
                            dialog.response(gtk::ResponseType::Accept);
                        });
                    }
                }
            });
            v.edit_task(Some(image_task), false);
            checks.push((
                "Paste screenshot saves an image with the task",
                v.store
                    .borrow()
                    .task_images(image_task)
                    .is_ok_and(|images| images.len() == 1 && images[0].mime == "image/png"),
            ));
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                for window in gtk::Window::list_toplevels() {
                    if let Ok(dialog) = window.downcast::<gtk::Dialog>()
                        && dialog.title().as_deref() == Some("Edit task")
                    {
                        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text("Pasted note");
                        if let Some(notes) = notes_view(dialog.upcast_ref()) {
                            notes.emit_by_name::<()>("paste-clipboard", &[]);
                        }
                        glib::timeout_add_local_once(Duration::from_millis(100), move || {
                            dialog.response(gtk::ResponseType::Accept)
                        });
                    }
                }
            });
            v.edit_task(Some(image_task), false);
            checks.push((
                "Text paste in Notes preserves its image",
                v.store
                    .borrow()
                    .get(image_task)
                    .unwrap()
                    .unwrap()
                    .description
                    .contains("Pasted note")
                    && v.store.borrow().task_images(image_task).unwrap().len() == 1,
            ));
            v.open_card(image_task);
            if let Some(card) = v.card.borrow().as_ref() {
                card.notes.insert(&mut card.notes.end_iter(), " · inline");
            }
            v.close_card();
            checks.push((
                "Inline notes edits keep attachments",
                v.store
                    .borrow()
                    .get(image_task)
                    .unwrap()
                    .unwrap()
                    .description
                    .ends_with(" · inline")
                    && v.store.borrow().task_images(image_task).unwrap().len() == 1,
            ));
            for save in [false, true] {
                glib::timeout_add_local_once(Duration::from_millis(150), move || {
                    for window in gtk::Window::list_toplevels() {
                        if let Ok(dialog) = window.downcast::<gtk::Dialog>()
                            && dialog.title().as_deref() == Some("Edit task")
                        {
                            if let Some(remove) = quick_button(&dialog, "Remove") {
                                remove.emit_clicked();
                            }
                            dialog.response(if save {
                                gtk::ResponseType::Accept
                            } else {
                                gtk::ResponseType::Cancel
                            });
                        }
                    }
                });
                v.edit_task(Some(image_task), false);
                checks.push((
                    if save {
                        "Saving image removal clears the attachment"
                    } else {
                        "Cancelling image removal preserves the attachment"
                    },
                    v.store
                        .borrow()
                        .task_images(image_task)
                        .is_ok_and(|images| images.len() == if save { 0 } else { 1 }),
                ));
            }

            // Task list mode: "Focus on this" pins progress without a timer.
            v.mode.set_active_id(Some("tasks"));
            let pinned = v.store.borrow().list("today").unwrap().last().unwrap().id;
            v.open_card(pinned);
            if let Some(focus) = quick_button(&v.task_preview, "Focus on this") {
                focus.emit_clicked();
            }
            checks.push((
                "Focus on this pins progress in task list mode without a timer",
                v.progress_id.get() == Some(pinned)
                    && !v.timer.borrow().running
                    && texts(&v.task_preview).iter().any(|t| t == "now"),
            ));
            v.mode.set_active_id(Some("focus"));
            v.open_card(pinned);
            if let Some(focus) = quick_button(&v.task_preview, "Focus on this") {
                focus.emit_clicked();
            }
            checks.push((
                "Focus on this starts focus on that task",
                v.timer.borrow().active == Some(pinned)
                    && v.timer.borrow().running
                    && v.open_card.get().is_none(),
            ));

            // Done: no dialog, a toast with Add note and Undo, and Done today.
            let target = v
                .store
                .borrow()
                .list("today")
                .unwrap()
                .into_iter()
                .find(|t| t.id != pinned)
                .unwrap();
            if let Some((check, _)) = task_parts(&v, &target.title) {
                check.set_active(true);
            }
            checks.push((
                "Ticking a task completes it immediately and shows the toast",
                v.store
                    .borrow()
                    .get(target.id)
                    .unwrap()
                    .is_some_and(|t| t.bucket == "done")
                    && !dialog_open()
                    && v.toast.is_visible()
                    && v.toast_label.text() == format!("Done · {}", target.title)
                    && v.toast_actions.is_visible()
                    && v.toast_timer.borrow().is_some(),
            ));
            if let Some(note) = quick_button(&v.toast, "Add note") {
                note.emit_clicked();
            }
            let note_open = v.toast_note.get_visible() && v.toast_note.is_focus();
            v.toast_note.set_text("Shipped it");
            v.toast_note.emit_activate();
            checks.push((
                "Add note saves the completion note to the store",
                note_open
                    && v.store
                        .borrow()
                        .get(target.id)
                        .unwrap()
                        .is_some_and(|t| t.done_solution == "Shipped it")
                    && v.toast_label.text() == "Note saved",
            ));
            if let Some(group) = with_class(&v.task_preview, "group-toggle")
                .into_iter()
                .find_map(|w| w.downcast::<gtk::Button>().ok())
            {
                group.emit_clicked();
            }
            checks.push((
                "Done today lists the task with its note",
                v.done_open.get()
                    && texts(&v.task_preview).iter().any(|t| t == "Shipped it")
                    && texts(&v.task_preview).iter().any(|t| t == &target.title),
            ));
            let remaining = v.timer.borrow().remaining;
            v.done.emit_clicked();
            checks.push((
                "Done in the focus strip completes the focus task",
                v.store
                    .borrow()
                    .get(pinned)
                    .unwrap()
                    .is_some_and(|t| t.bucket == "done")
                    && v.timer.borrow().active != Some(pinned)
                    && v.toast_actions.is_visible(),
            ));
            settle(150);
            let _ = v.screenshot(&dir.join("done-toast.png"));
            if let Some(undo) = quick_button(&v.toast, "Undo") {
                undo.emit_clicked();
            }
            checks.push((
                "Undo restores the task and the running focus timer",
                v.store
                    .borrow()
                    .get(pinned)
                    .unwrap()
                    .is_some_and(|t| t.bucket == "today")
                    && v.timer.borrow().active == Some(pinned)
                    && v.timer.borrow().running
                    && v.timer.borrow().remaining == remaining
                    && !v.toast.is_visible(),
            ));
            v.toggle.emit_clicked();

            // Lists: Today / Inbox / All switcher, + adds to the selected list.
            {
                let mut store = v.store.borrow_mut();
                for title in ["Read the GTK drag docs", "Plan the next release"] {
                    let _ = store.add(title, "support", "inbox", "", "", "", false);
                }
            }
            v.refresh();
            settle(150);
            let tab_text = |name: &str| {
                tab(&v, name)
                    .and_then(|b| b.label())
                    .map(|l| l.to_string())
                    .unwrap_or_default()
            };
            checks.push((
                "List switcher shows Today, Inbox, and All with counts",
                tab_text("today") == format!("Today {}", ids(&v, "today").len())
                    && tab_text("inbox") == format!("Inbox {}", ids(&v, "inbox").len())
                    && tab_text("all") == "All"
                    && tab(&v, "today").is_some_and(|t| has(&t, "active"))
                    && shown(&v) == ids(&v, "today"),
            ));
            let _ = v.screenshot(&dir.join("lists-today.png"));
            if let Some(tab) = tab(&v, "inbox") {
                tab.emit_clicked();
            }
            checks.push((
                "Inbox tab shows only Inbox tasks and the choice persists",
                shown(&v) == ids(&v, "inbox")
                    && v.prefs.borrow()["list"] == "inbox"
                    && tab(&v, "inbox").is_some_and(|t| has(&t, "active")),
            ));
            v.add_task.emit_clicked();
            v.add_entry.set_text("Inbox via plus");
            v.add_entry.emit_activate();
            escape(&v);
            let titles = |bucket: &str| {
                v.store
                    .borrow()
                    .list(bucket)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|t| t.title)
                    .collect::<Vec<_>>()
            };
            checks.push((
                "Plus adds to the selected list",
                titles("inbox").iter().any(|t| t == "Inbox via plus")
                    && !titles("today").iter().any(|t| t == "Inbox via plus")
                    && tab_text("inbox") == format!("Inbox {}", ids(&v, "inbox").len()),
            ));
            settle(150);
            let _ = v.screenshot(&dir.join("lists-inbox.png"));
            if let Some(tab) = tab(&v, "all") {
                tab.emit_clicked();
            }
            let groups = with_class(&v.task_preview, "group-label")
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Label>().ok())
                .map(|l| l.text().to_string())
                .collect::<Vec<_>>();
            checks.push((
                "All shows Today then Inbox under group labels",
                groups == ["Today", "Inbox"]
                    && shown(&v) == [ids(&v, "today"), ids(&v, "inbox")].concat(),
            ));
            settle(150);
            let _ = v.screenshot(&dir.join("lists-all.png"));

            // Drag to reorder: the same drag_over/drop_dragged path the pointer uses.
            v.set_list_view("inbox");
            settle(150);
            let body = v.panel.clone().upcast::<gtk::Widget>();
            let order = ids(&v, "inbox");
            let last = *order.last().unwrap();
            let first_row = v.row_widget(order[1]).unwrap();
            let (x, y) = first_row
                .translate_coordinates(&body, 8, 2)
                .unwrap_or_default();
            v.begin_row_drag(last, 0.);
            v.drag_over(x, y);
            let line = has(&first_row, "drop-before")
                && v.row_widget(last).is_some_and(|row| has(&row, "dragging"));
            settle(100);
            let _ = v.screenshot(&dir.join("drag-indicator.png"));
            v.drop_dragged();
            let mut expected = vec![order[0], last];
            expected.extend(&order[1..order.len() - 1]);
            checks.push((
                "Dragging a row shows a 2px drop line and persists the new order",
                line && ids(&v, "inbox") == expected && shown(&v) == expected,
            ));
            settle(150);
            // A real pointer drag on a title: press, move past the threshold, release.
            let order = ids(&v, "inbox");
            let mover = order[2];
            let title = v.row_title(mover).unwrap();
            let (_, top) = v
                .row_widget(order[0])
                .and_then(|row| row.translate_coordinates(&title, 0, 3))
                .unwrap_or_default();
            pointer(&title, gdk::EventType::ButtonPress, 10., 8.);
            pointer(&title, gdk::EventType::MotionNotify, 10., 0.);
            pointer(&title, gdk::EventType::MotionNotify, 10., f64::from(top));
            pointer(&title, gdk::EventType::ButtonRelease, 10., f64::from(top));
            settle(150);
            let mut expected = vec![mover];
            expected.extend(order.iter().filter(|id| **id != mover));
            checks.push((
                "A pointer drag on a title reorders without opening the card",
                ids(&v, "inbox") == expected
                    && v.open_card.get().is_none()
                    && v.row_drag.borrow().is_none()
                    && !v.drag_click.get(),
            ));
            settle(150);
            let moved = ids(&v, "inbox")[0];
            let today_tab = tab(&v, "today").unwrap();
            let (x, y) = today_tab
                .translate_coordinates(&body, 4, 4)
                .unwrap_or_default();
            v.begin_row_drag(moved, 0.);
            v.drag_over(x, y);
            let marked = has(&today_tab, "drop-target");
            v.drop_dragged();
            checks.push((
                "Dropping a row on the Today tab moves it to Today",
                marked && bucket(&v, moved).as_deref() == Some("today"),
            ));

            // Keyboard: Alt+Up/Down reorder; Up/Down/Enter/Space/Delete on the cursor.
            v.set_list_view("today");
            settle(150);
            let order = ids(&v, "today");
            let second = order[1];
            v.set_cursor(Some(second));
            key(&v, gdk::keys::constants::Up, true);
            let raised = ids(&v, "today")[0] == second;
            key(&v, gdk::keys::constants::Down, true);
            checks.push((
                "Alt+Up/Down reorders the highlighted task and persists",
                raised && ids(&v, "today") == order && v.cursor.get() == Some(second),
            ));
            v.set_cursor(None);
            key(&v, gdk::keys::constants::Down, false);
            let first = v.cursor.get() == Some(order[0]);
            key(&v, gdk::keys::constants::Down, false);
            let next = v.cursor.get() == Some(order[1]);
            key(&v, gdk::keys::constants::Up, false);
            let back = v.cursor.get() == Some(order[0]);
            let painted = v
                .row_widget(order[0])
                .is_some_and(|row| has(&row, "cursor"));
            key(&v, gdk::keys::constants::Return, false);
            let opened = v.open_card.get() == Some(order[0]) && !dialog_open();
            escape(&v);
            checks.push((
                "Up/Down move a visible highlight and Enter opens the card",
                first && next && back && painted && opened && v.open_card.get().is_none(),
            ));
            settle(100);
            let _ = v.screenshot(&dir.join("keyboard-cursor.png"));
            key(&v, gdk::keys::constants::Down, false);
            let target = v.cursor.get().unwrap_or_default();
            let neighbor = v.neighbor(target);
            key(&v, gdk::keys::constants::space, false);
            checks.push((
                "Space completes the highlighted task and moves the highlight on",
                bucket(&v, target).as_deref() == Some("done")
                    && v.cursor.get() == neighbor
                    && v.toast.is_visible()
                    && v.toast_note_button.is_visible(),
            ));
            if let Some(undo) = quick_button(&v.toast, "Undo") {
                undo.emit_clicked();
            }
            v.set_cursor(Some(target));
            key(&v, gdk::keys::constants::Delete, false);
            let deleted = bucket(&v, target).is_none()
                && v.toast_label.text().starts_with("Deleted · ")
                && !dialog_open();
            if let Some(undo) = quick_button(&v.toast, "Undo") {
                undo.emit_clicked();
            }
            checks.push((
                "Delete removes the highlighted task and Undo restores it in place",
                deleted && ids(&v, "today") == order,
            ));
            v.set_cursor(Some(target));
            v.minimize.grab_focus();
            key(&v, gdk::keys::constants::space, false);
            checks.push((
                "Focus leaving the row ends the highlight; Space then leaves tasks alone",
                v.cursor.get().is_none() && bucket(&v, target).as_deref() == Some("today"),
            ));

            // Row menu: Move to Inbox, then Delete with Undo; no dialogs.
            let victim = *order.last().unwrap();
            let victim_title = v.store.borrow().get(victim).unwrap().unwrap().title;
            let _ = v.store.borrow().add_subtask(victim, "Survives undo");
            let menu = v.row_menu(victim);
            let labels = menu
                .children()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::MenuItem>().ok())
                .filter_map(|item| item.label().map(|l| l.to_string()))
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>();
            if let Some(row) = v.row_widget(victim) {
                menu.popup_at_widget(&row, gdk::Gravity::SouthWest, gdk::Gravity::NorthWest, None);
                settle(200);
                if let Some(window) = menu.toplevel() {
                    let _ = capture_widget(&window, &dir.join("row-menu.png"));
                }
                menu.popdown();
            }
            if let Some(item) = menu_item(&menu, "Move to Inbox") {
                item.activate();
            }
            checks.push((
                "Row menu lists move, schedule, focus, delete and moves to Inbox",
                labels == ["Move to Inbox", "Schedule…", "Focus on this", "Delete"]
                    && bucket(&v, victim).as_deref() == Some("inbox")
                    && !dialog_open(),
            ));
            let position = v.store.borrow().get(victim).unwrap().unwrap().position;
            if let Some(item) = menu_item(&v.row_menu(victim), "Delete") {
                item.activate();
            }
            let deleted = bucket(&v, victim).is_none()
                && v.toast.is_visible()
                && v.toast_label.text() == format!("Deleted · {victim_title}")
                && !v.toast_note_button.is_visible()
                && quick_button(&v.toast, "Undo").is_some_and(|b| b.is_visible())
                && !dialog_open();
            settle(100);
            let _ = v.screenshot(&dir.join("delete-toast.png"));
            if let Some(undo) = quick_button(&v.toast, "Undo") {
                undo.emit_clicked();
            }
            checks.push((
                "Row menu Delete is immediate, and Undo restores the task and its subtasks",
                deleted
                    && v.store
                        .borrow()
                        .get(victim)
                        .unwrap()
                        .is_some_and(|t| t.bucket == "inbox" && t.position == position)
                    && v.store
                        .borrow()
                        .subtasks(victim)
                        .is_ok_and(|s| s.len() == 1),
            ));

            // Many tasks: the body scrolls, the open card scrolls into view, width holds.
            {
                let mut store = v.store.borrow_mut();
                let _ = store.add(
                    "A very long task title that should end in an ellipsis instead of widening the panel",
                    "support",
                    "inbox",
                    "",
                    "",
                    "",
                    false,
                );
                for n in 1..=24 {
                    let _ = store.add(
                        &format!("Backlog item {n}"),
                        "support",
                        "inbox",
                        "",
                        "",
                        "",
                        false,
                    );
                }
            }
            v.set_list_view("all");
            v.refresh();
            settle(200);
            let tail = *ids(&v, "inbox").last().unwrap();
            v.open_card(tail);
            settle(300);
            let adjustment = v.body_view.vadjustment();
            let content = v.task_preview.parent().unwrap();
            let revealed = v.row_widget(tail).is_some_and(|row| {
                row.translate_coordinates(&content, 0, 0)
                    .is_some_and(|(_, y)| {
                        let (top, bottom) = (f64::from(y), f64::from(y + row.allocated_height()));
                        adjustment.value() > 0.
                            && top >= adjustment.value() - 1.
                            && bottom <= adjustment.value() + adjustment.page_size() + 1.
                    })
            });
            checks.push((
                "Long lists scroll inside a capped body and the open card scrolls into view",
                revealed
                    && v.body_view.allocated_height() <= 424
                    && adjustment.upper() > adjustment.page_size(),
            ));
            let _ = v.screenshot(&dir.join("lists-many.png"));
            v.close_card();
            if let Some(width) = find_width(v.queue.upcast_ref()) {
                let before = width.value();
                let mut stable = true;
                for size in [280, 320, 440] {
                    width.set_value(f64::from(size));
                    for view in ["all", "inbox", "today"] {
                        v.set_list_view(view);
                        settle(150);
                        stable &= v.pet.size().0 == size;
                    }
                    if size == 280 {
                        v.set_list_view("all");
                        settle(150);
                        let _ = v.screenshot(&dir.join("lists-all-280.png"));
                    }
                }
                width.set_value(before);
                checks.push((
                    "List views keep the configured width at 280, 320, 440",
                    stable,
                ));
            } else {
                checks.push((
                    "List views keep the configured width at 280, 320, 440",
                    false,
                ));
            }
            for id in ids(&v, "inbox") {
                let title = v.store.borrow().get(id).unwrap().unwrap().title;
                if title.starts_with("Backlog item") || title.starts_with("A very long") {
                    let _ = v.store.borrow_mut().delete(id);
                }
            }
            v.set_list_view("today");
            v.set_cursor(None);
            v.refresh();
            v.hide_toast();

            // Pet mode: only the pet; a click shows four shortcuts.
            v.show_pet.set_active(true);
            settle(200);
            checks.push((
                "Pet mode shows only the pet with a needs-you dot",
                v.compact_pet()
                    && v.pet_area.is_visible()
                    && v.image.is_visible()
                    && !v.panel.is_visible()
                    && v.pet_dot.is_visible(),
            ));
            v.toggle_pet_controls();
            settle(150);
            let shortcuts = v
                .pet_actions
                .children()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Button>().ok())
                .filter(|b| b.is_drawable())
                .filter_map(|b| b.label().map(|l| l.to_string()))
                .collect::<Vec<_>>();
            checks.push((
                "Clicking the pet shows four labeled shortcuts",
                shortcuts
                    == [
                        "Add task",
                        "Start focus",
                        "Activity · 2 need you",
                        "Open panel",
                    ],
            ));
            let _ = v.screenshot(&dir.join("pet-open.png"));
            escape(&v);
            checks.push((
                "Escape hides the pet shortcuts",
                !v.pet_actions.is_visible(),
            ));
            v.toggle_pet_controls();
            v.toggle_pet_controls();
            let hidden = !v.pet_actions.is_visible();
            v.toggle_pet_controls();
            if let Some(open) = quick_button(&v.pet_actions, "Open panel") {
                open.emit_clicked();
            }
            checks.push((
                "Clicking the pet again hides shortcuts; Open panel shows the panel",
                hidden && v.panel.is_visible() && !v.pet_actions.is_visible(),
            ));
            escape(&v);
            v.toggle_timer();
            checks.push((
                "Pet mode shows the running time under the pet",
                !v.panel.is_visible()
                    && v.pet_time.is_visible()
                    && v.pet_time.text() == v.time.text(),
            ));
            v.toggle_timer();
            v.show_pet.set_active(false);
            settle(200);
            checks.push((
                "Turning the pet off restores the panel",
                !v.pet_area.is_visible()
                    && v.panel.is_visible()
                    && v.animation.borrow().is_none()
                    && v.pet.size().0 == v.companion.width_request(),
            ));

            v.search.set_text("BB running");
            v.search.emit_by_name::<()>("search-changed", &[]);
            checks.push((
                "Thread search",
                v.agents_box.children().len() == 1
                    && v.agents_box.children()[0].is::<gtk::Button>(),
            ));
            v.search.set_text("");
            v.search.emit_by_name::<()>("search-changed", &[]);
            let running = v.timer.borrow().running;
            v.timer.borrow_mut().running = true;
            v.detour_guard.borrow_mut().reset_detour();
            let distraction = desktop::WindowInfo {
                id: 400,
                title: "YouTube test".into(),
                class: "browser".into(),
            };
            v.guard_window(Some(distraction.clone()), 100.0);
            checks.push((
                "Focus guard displays the distraction countdown with Back to work",
                v.guard_status.text().contains("00:20")
                    && !v.overlay.is_visible()
                    && v.guard_row.is_visible()
                    && v.back_work.is_visible(),
            ));
            v.guard_window(Some(distraction.clone()), 121.0);
            checks.push((
                "Distraction threshold opens the real focus reminder",
                v.overlay.is_visible(),
            ));
            v.detour_guard.borrow_mut().snooze(122.0, 120);
            v.guard_window(Some(distraction.clone()), 123.0);
            checks.push((
                "Snoozing hides the reminder and shows remaining time",
                !v.overlay.is_visible()
                    && v.guard_status.text().contains("01:59")
                    && !v.back_work.is_visible(),
            ));
            v.guard_window(None, 124.0);
            checks.push((
                "Unavailable monitoring is visible instead of silently appearing active",
                v.guard_status.text() == "Cannot read active window" && v.guard_row.is_visible(),
            ));
            v.timer.borrow_mut().running = false;
            v.guard_window(Some(distraction), 125.0);
            checks.push((
                "Paused focus does not trigger a distraction alert",
                !v.overlay.is_visible()
                    && v.guard_status.text() == "Guard paused"
                    && !v.guard_row.is_visible(),
            ));
            v.mode.set_active_id(Some("tasks"));
            checks.push(("Task list hides focus controls", !v.strip.is_visible()));
            v.mode.set_active_id(Some("focus"));
            v.timer.borrow_mut().running = running;
            v.detour_guard.borrow_mut().reset_detour();
            v.show_detour("Test focus reminder");
            checks.push(("Focus reminder opens", v.overlay.is_visible()));
            v.snooze_button.emit_clicked();
            checks.push(("Focus reminder can snooze", !v.overlay.is_visible()));
            v.guard_row.hide();
            v.show_toast("Timeout check", false, 1);
            if v.done_open.get() {
                v.done_open.set(false);
                v.refresh_task_preview();
            }
            if !v.timer.borrow().running {
                v.toggle.emit_clicked();
            }
            let weak = Rc::downgrade(&v);
            glib::timeout_add_local_once(Duration::from_secs(2), move || {
                if let Some(v) = weak.upgrade() {
                    checks.push(("Toast hides after its timeout", !v.toast.is_visible()));
                    v.minimize.emit_clicked();
                    settle(150);
                    checks.push((
                        "Minimize keeps header and focus strip, hides the list",
                        v.minimized.get()
                            && !v.body_view.is_visible()
                            && v.heading.is_visible()
                            && v.prefs.borrow()["minimized"] == true,
                    ));
                    let _ = v.screenshot(&dir.join("minimized.png"));
                    v.activity.emit_clicked();
                    settle(100);
                    let restored = !v.minimized.get() && v.body_view.is_visible();
                    v.activity.emit_clicked();
                    v.navigation_key(
                        gdk::keys::constants::m,
                        gdk::ModifierType::CONTROL_MASK,
                        false,
                    );
                    let by_key = v.minimized.get();
                    v.navigation_key(
                        gdk::keys::constants::m,
                        gdk::ModifierType::CONTROL_MASK,
                        false,
                    );
                    checks.push((
                        "Activity restores a minimized panel; Ctrl+M toggles",
                        restored && by_key && !v.minimized.get() && v.body_view.is_visible(),
                    ));
                    v.hide_panel();
                    settle(100);
                    let hidden = !v.pet.is_visible();
                    v.command("SHOW");
                    settle(100);
                    checks.push((
                        "Hide Anchor hides the window; SHOW brings it back",
                        hidden && v.pet.is_visible(),
                    ));
                    let _ = capture_widget(&v.queue, &dir.join("queue.png"));
                    let _ = v.screenshot(&dir.join("panel-tasks.png"));
                    let passed = checks.iter().all(|(_, ok)| *ok);
                    let report = checks
                        .iter()
                        .map(|(name, ok)| {
                            json!({"name":name,"status":if *ok{"passed"}else{"failed"}})
                        })
                        .collect::<Vec<_>>();
                    let _ = fs::write(
                        dir.join("ui-tests.json"),
                        serde_json::to_vec_pretty(&report).unwrap_or_default(),
                    );
                    v.shutdown();
                    std::process::exit(if passed { 0 } else { 1 });
                }
            });
        });
    }
    pub fn screenshot(&self, path: &Path) -> Result<()> {
        capture_widget(&self.pet, path)
    }
}
fn open_thread(id: &str) {
    if store::thread_id(id).as_deref() != Some(id) {
        return;
    }
    if let Err(e) = Command::new("bb").args(["thread", "open", id]).spawn() {
        eprintln!("Cannot open BB thread: {e}");
    }
}

mod desktop;
mod hooks;
mod icons;
mod pets;
mod sessions;
mod store;
mod task_images;
mod timer;
mod ui;
use fs2::FileExt;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell,
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    time::Duration,
};
fn socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            ui::config_path()
                .parent()
                .unwrap_or(Path::new("."))
                .to_owned()
        })
        .join("focus-anchor-rust.sock")
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let Some(index) = args.iter().position(|a| a == "--emit-claude") {
        if let Some(event) = args.get(index + 1) {
            let _ = hooks::emit(event);
        }
        return;
    }
    if let Err(e) = run(args) {
        eprintln!("Focus Anchor: {e}");
        std::process::exit(1);
    }
}
fn run(args: Vec<String>) -> store::Result<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Focus Anchor / achor (Rust)\n\n  focus-anchor                  HUD, task management, and optional imported pet\n  focus-anchor --queue          Open task queue\n  focus-anchor --capture        Capture task\n  focus-anchor --sela           Urgent interruption\n  focus-anchor --pets           Choose Anchor, None, or import a pet package\n  focus-anchor --agents         Show BB, Codex, and Claude sessions\n  focus-anchor --no-pet         Show task manager without pet window\n  focus-anchor --status         Print active task\n  focus-anchor --week           Print completed tasks this week\n  focus-anchor --export [scope] Export Markdown: all/week/today\n  focus-anchor --import-pet PATH Import pet.json or ZIP\n  focus-anchor --list-pets      List discovered packages\n  focus-anchor --setup-claude-hooks  Add local status hooks, preserving settings\n  focus-anchor --version\n"
        );
        return Ok(());
    }
    if args.iter().any(|a| a == "--version") {
        println!("focus-anchor {} (Rust)", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if let Some(index) = args.iter().position(|a| a == "--import-pet") {
        let path = args.get(index + 1).ok_or("Specify a pet package path")?;
        let imported = pets::import(Path::new(path), &store::data_dir().join("pets"))?;
        println!(
            "Imported {}\n{}",
            imported.name,
            imported.manifest.display()
        );
        return Ok(());
    }
    if args.iter().any(|a| a == "--list-pets") {
        for pet in pets::discover() {
            println!("{}\t{}\t{}", pet.source, pet.name, pet.manifest.display());
        }
        return Ok(());
    }
    if args.iter().any(|a| a == "--setup-claude-hooks") {
        let path = hooks::install(&hooks::default_settings(), &std::env::current_exe()?)?;
        println!("Claude hooks: {}", path.display());
        return Ok(());
    }
    if args
        .iter()
        .any(|a| a == "--status" || a == "--week" || a == "--export")
    {
        let store = store::Store::open(&store::db_path())?;
        if args.iter().any(|a| a == "--status") {
            match store.active()? {
                Some(task) => println!("#1 [{}] {} -> {}", task.kind, task.title, task.next_step),
                None => println!("No active task today."),
            }
        } else {
            let scope = if args.iter().any(|a| a == "--week") {
                "week"
            } else {
                args.iter()
                    .position(|a| a == "--export")
                    .and_then(|i| args.get(i + 1))
                    .map(String::as_str)
                    .unwrap_or("all")
            };
            print!("{}", store.report(scope)?);
        }
        return Ok(());
    }
    let smoke = args
        .iter()
        .position(|a| a == "--self-test-ui")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    if let Some(dir) = &smoke {
        fs::create_dir_all(dir)?;
        unsafe {
            std::env::set_var("FOCUS_ANCHOR_DB", dir.join("data.db"));
            std::env::set_var("FOCUS_ANCHOR_CONFIG", dir.join("achor.json"));
            std::env::set_var("XDG_DATA_HOME", dir.join("share"));
        }
    }
    let command = if args.iter().any(|a| a == "--calendar") {
        "CALENDAR"
    } else if args.iter().any(|a| a == "--queue") {
        "QUEUE"
    } else if args.iter().any(|a| a == "--capture") {
        "CAPTURE"
    } else if args.iter().any(|a| a == "--sela") {
        "SELA"
    } else if args.iter().any(|a| a == "--pets") {
        "PETS"
    } else if args.iter().any(|a| a == "--agents") {
        "AGENTS"
    } else if args.iter().any(|a| a == "--quit") {
        "QUIT"
    } else {
        "SHOW"
    };
    let ipc = if let Some(dir) = &smoke {
        dir.join("ipc.sock")
    } else {
        socket_path()
    };
    if smoke.is_none()
        && let Ok(mut stream) = UnixStream::connect(&ipc)
    {
        stream.write_all(command.as_bytes())?;
        return Ok(());
    }
    if command == "QUIT" {
        return Ok(());
    }
    let config = ui::config_path();
    fs::create_dir_all(config.parent().ok_or("Invalid config folder")?)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config.with_extension("lock"))?;
    lock.try_lock_exclusive()
        .map_err(|_| "Focus Anchor is already running")?;
    // UI language is English; the local timezone and UTF-8 task content stay unchanged.
    unsafe {
        std::env::set_var("LANGUAGE", "en");
        std::env::set_var("LC_TIME", "C");
    }
    // GTK uses XWayland so above/all-workspace hints remain available on GNOME.
    if std::env::var_os("GDK_BACKEND").is_none() {
        unsafe {
            std::env::set_var("GDK_BACKEND", "x11");
        }
    }
    let _ = fs::remove_file(&ipc);
    let listener = UnixListener::bind(&ipc)?;
    listener.set_nonblocking(true)?;
    let (tx, rx) = mpsc::channel::<String>();
    let rx = Rc::new(RefCell::new(rx));
    let app = gtk::Application::new(
        Some("app.focusanchor.Achor"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    let state: Rc<RefCell<Option<Rc<ui::View>>>> = Rc::new(RefCell::new(None));
    let state_on = state.clone();
    let demo = smoke.clone();
    let no_pet = args.iter().any(|a| a == "--no-pet");
    app.connect_activate(move |app| {
        if state_on.borrow().is_some() {
            return;
        }
        let store = match store::Store::open(&store::db_path()) {
            Ok(store) => store,
            Err(e) => {
                eprintln!("Cannot open task data: {e}");
                app.quit();
                return;
            }
        };
        let view = ui::View::build(app, store, no_pet, demo.is_some());
        if let Some(dir) = &demo {
            view.self_test(dir);
        } else {
            let weak = Rc::downgrade(&view);
            glib::idle_add_local_once(move || {
                if let Some(view) = weak.upgrade() {
                    view.command(command);
                }
            });
        }
        *state_on.borrow_mut() = Some(view);
    });
    let input_state = state.clone();
    glib::timeout_add_local(Duration::from_millis(150), move || {
        while let Ok((stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
            let mut bytes = vec![];
            if stream.take(256).read_to_end(&mut bytes).is_ok() {
                let _ = tx.send(String::from_utf8_lossy(&bytes).trim().to_owned());
            }
        }
        while let Ok(command) = rx.borrow_mut().try_recv() {
            if let Some(view) = input_state.borrow().as_ref() {
                view.command(&command);
            }
        }
        glib::ControlFlow::Continue
    });
    app.run_with_args(&["focus-anchor"]);
    if let Some(view) = state.borrow_mut().take() {
        view.shutdown();
    }
    let _ = fs::remove_file(ipc);
    Ok(())
}

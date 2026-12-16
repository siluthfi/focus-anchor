//! Command-line flags. Read-only flags (`--status`, `--week`, `--version`) run without the UI;
//! the rest either start the app with an action or are forwarded to the running instance.

use focus_anchor_core::i18n::{set_language, tr};
use focus_anchor_core::store::local_now;
use focus_anchor_core::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Capture,
    Sela,
    Queue,
    Pets,
    Activity,
    Calendar,
    Show,
    Quit,
}

pub enum Outcome {
    Exit(i32),
    Launch(Option<Action>),
}

const HELP: &str = "focus-anchor — single-task HUD, interrupt stack and detour guard

USAGE: focus-anchor [FLAG]

  --capture         open the quick-capture popup
  --sela            open the urgent interrupt (Sela) popup
  --queue           open the queue window
  --pets            choose or import a pet
  --agents          open the activity list
  --calendar        open the task calendar
  --list-pets       list available packages
  --import-pet PATH import a local pet package
  --status          print the active #1 task
  --week            print this week's completed tasks as Markdown
  --lang auto|en|id language for --status / --week
  --quit            ask the running instance to quit
  --version         print the version
";

pub fn action_from_args<'a>(args: impl Iterator<Item = &'a str>) -> Option<Action> {
    let mut action = None;
    for arg in args {
        action = match arg {
            "--capture" => Some(Action::Capture),
            "--sela" => Some(Action::Sela),
            "--queue" => Some(Action::Queue),
            "--pets" => Some(Action::Pets),
            "--agents" => Some(Action::Activity),
            "--calendar" => Some(Action::Calendar),
            "--quit" => Some(Action::Quit),
            "--show" => Some(Action::Show),
            _ => action,
        };
    }
    action
}

/// A GUI-subsystem exe has no console: borrow the parent's so `--status` prints in the terminal.
fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

pub fn handle() -> Outcome {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(event) = args
        .iter()
        .position(|a| a == "--emit-claude")
        .and_then(|i| args.get(i + 1))
    {
        let _ = focus_anchor_core::hooks::emit(event);
        return Outcome::Exit(0);
    }
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let lang = args
        .iter()
        .position(|a| a == "--lang")
        .and_then(|i| args.get(i + 1))
        .cloned();

    if has("--list-pets") {
        attach_console();
        for pet in focus_anchor_core::pets::discover_pets(None) {
            println!("{}\t{}\t{}", pet.source, pet.display_name, pet.id);
        }
        return Outcome::Exit(0);
    }
    if let Some(index) = args.iter().position(|a| a == "--import-pet") {
        attach_console();
        let Some(path) = args.get(index + 1) else {
            eprintln!("Specify a pet package path");
            return Outcome::Exit(1);
        };
        return match focus_anchor_core::petpacks::import(
            std::path::Path::new(path),
            &focus_anchor_core::paths::data_dir().join("pets"),
        ) {
            Ok(pet) => {
                println!("Imported {}", pet.name);
                Outcome::Exit(0)
            }
            Err(error) => {
                eprintln!("{error}");
                Outcome::Exit(1)
            }
        };
    }
    if has("--help") || has("-h") {
        attach_console();
        print!("{HELP}");
        return Outcome::Exit(0);
    }
    if has("--version") {
        attach_console();
        println!("focus-anchor {}", env!("CARGO_PKG_VERSION"));
        return Outcome::Exit(0);
    }
    if has("--status") || has("--week") {
        attach_console();
        let store = match Store::open_default() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("focus-anchor: {e}");
                return Outcome::Exit(1);
            }
        };
        set_language(&lang.unwrap_or_else(|| store.get_setting("language")));
        if has("--week") {
            match store.format_completed_markdown("week", local_now(), None) {
                Ok(md) => print!("{md}"),
                Err(e) => {
                    eprintln!("focus-anchor: {e}");
                    return Outcome::Exit(1);
                }
            }
        } else {
            match store.get_active_task() {
                Ok(Some(t)) => {
                    let step = if t.next_step.is_empty() {
                        String::new()
                    } else {
                        format!(" -> {}", t.next_step)
                    };
                    let n = store
                        .list_tasks("today")
                        .map(|v| v.len())
                        .unwrap_or(0)
                        .to_string();
                    println!(
                        "{}",
                        tr(
                            "cli.status",
                            &[
                                ("kind", &t.kind),
                                ("title", &t.title),
                                ("step", &step),
                                ("n", &n)
                            ]
                        )
                    );
                }
                _ => println!("{}", tr("cli.no_active", &[])),
            }
        }
        return Outcome::Exit(0);
    }
    Outcome::Launch(action_from_args(args.iter().map(String::as_str)))
}

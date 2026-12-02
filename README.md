# Focus Anchor

Lightweight Linux desktop focus & task companion (**Python 3 + GTK 3 + SQLite + X11**) built for developers juggling major multi-session work and frequent small support tasks.

## Features

- **Always-on-Top Mini HUD (1 Screen = 1 Task)** — displays active task `#1`, optional next-step / first open subtask, 25-minute timebox, and 1-click actions (`Start/Pause`, `Done`, `Sela`, `Return to Work`, `Subtasks`, `Linked BB Threads`, `Queue`, `Quick Capture`).
- **Strict Daily Queue + Visual WIP Limit** — `#1..#N` active context slots (default `3`, configurable in Settings) separated from waiting today tasks, plus an `Inbox` tab.
- **Sela (Context Stack)** — park the current task when an urgent support request interrupts; completing the interruption automatically restores the previous task and its work window.
- **Descriptions, Subtasks & Done Notes** — optional multi-line descriptions, per-task subtask checklists, and optional post-completion notes (**Problem / Solution / Action**) editable anytime in the `Selesai` tab.
- **Weekly Markdown Export** — review completed tasks by week/day/all, copy as Markdown, export `.md`, or run `focus-anchor --week`.
- **X11 Detour Guard & Auto-Return** — remembers your last work window; gives a configurable grace period for chat apps (default 2m) and a fast nudge for entertainment sites (default 20s). *(Requires X11 / Ubuntu on Xorg for window inspection & always-on-top.)*
- **Desktop Companion Pet + Optional BB Integration** — loads local Codex v1/v2 spritesheets from `~/.codex/pets/` and pairs with the optional `bb-plugin-focus-anchor/` bridge plugin to show live BB thread cards underneath the pet and jump straight to threads on click.

## Requirements

- Linux desktop (**X11 / Xorg** recommended for Always-on-Top and window watcher)
- Python 3.10+, GTK 3 (`python3-gi`, `gir1.2-gtk-3.0`), `xprop`

## Quick Install

```bash
git clone https://github.com/siluthfi/focus-anchor.git
cd focus-anchor
./install.sh
```

Run:

```bash
focus-anchor            # Launch Mini HUD + Companion Pet
focus-anchor --capture  # Instant quick-capture popup
focus-anchor --sela     # Urgent interruption popup
focus-anchor --queue    # Open Queue / Inbox / Selesai / Settings
focus-anchor --week     # Print this week's completed tasks in Markdown
focus-anchor --status   # Print current #1 task
```

Optional GNOME global shortcut (`Super+Shift+T`):

```bash
./scripts/setup-shortcut.sh
```

## Optional: BB Thread Bridge (`bb-plugin-focus-anchor`)

1. Install `./bb-plugin-focus-anchor` on your BB server (`bb plugin install <path>`), setting `FOCUS_ANCHOR_HOST_NAME` and `FOCUS_ANCHOR_STATE_PATH` if the server is remote.
2. To enable 1-click jumping directly to a thread, save your plugin token (`bb plugin token focus-anchor`) into `~/.config/focus-anchor/bb-open.json` (`chmod 600`):

```json
{
  "token": "<your-plugin-token>",
  "sshHost": "<optional-ssh-alias-if-remote>"
}
```

## Tests

```bash
python3 -m unittest discover -s tests -v
```

## License

MIT

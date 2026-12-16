# Focus Anchor / achor

Lightweight task and focus app written in Rust, with native GTK on Linux and Tauri on Windows. Keeps Focus Anchor's tasks, calendar, focus timer, distraction monitoring, and BB/Codex/Claude activity.

## Task management

The floating panel uses one header: Anchor, date, Add task, Tasks, Activity, and More. Tasks and Activity sit beside Add task, with no separate navigation row. Thin separators distinguish Add, Tasks, Activity, and the content below. Both controls stay visible, with an underline and selected state when their panel is open; click again to collapse. No pet, animation, or pet settings. The default width is 320 pixels; adjust it in Settings from 280 to 440 pixels. Drag the header to move the panel.

- **Tasks** opens or collapses up to three task rows. The heading reads “2 tasks for today” rather than an unexplained number. Click a task title to open its read-only details: notes, images, dates, subtasks, linked threads, and completion notes. Edit task is a separate action. Done and Edit stay beside each title; More contains the remaining task actions. All tasks opens the full manager.
- **More** opens All tasks, Activity, Calendar, or Settings. Working status stays visible while agents are active; click it for the active-agent tray.
- **More → Mark in progress** on a task pins its name without starting a timer. Done clears that marker.

Choose **Task list** or **Focus timer** only in Settings → Mode. Task list has no Play or timer controls. Focus timer places the task and clock together, with Start/Pause, Done, Back to work, Interrupt, and Edit on one control row. Guard opens monitoring settings; normal monitoring uses this compact control, while distraction countdowns, snooze, and unavailable monitoring get a separate status line. Subtasks, linked BB threads, and switching tasks remain in More. Capture does not ask for a mode.

Distraction alerts use window/tab titles, not browser URLs. The defaults allow 20 seconds on entertainment windows and 2 minutes on chat, then show Back to work / Snooze. Configure keywords, grace periods, and alerts in Settings. Switching to another work tab does not trigger an alert. Pausing focus disables alerts.

Shortcuts while Anchor is focused: Ctrl+N Add task, Ctrl+1 Tasks, Ctrl+2 Activity, Ctrl+3 Calendar, Ctrl+, Settings, Escape collapse/close.

New tasks need only a title. Notes is always visible; Next step and Due time live in More details. Existing task databases, subtasks, linked threads, notes, calendar dates, and exports are preserved. Legacy pet packages are left untouched but no longer rendered by the app.

Settings → **Open Anchor at login** controls launching after desktop sign-in. Native Linux creates/removes its own XDG autostart entry; Windows uses its existing login-startup integration. Adding this option does not enable it automatically.

## Install a release

Linux x86_64 with GTK 3 and Windows 10/11 x86_64 (WebView2) are supported. On Debian/Ubuntu, install the runtime with
`sudo apt install libgtk-3-0 webp-pixbuf-loader`. X11 and XWayland display the panel. Native Wayland window titles are read through desktop accessibility when the focused app exposes it. Monitoring reports unavailable windows instead of silently treating them as work. Returning to a Wayland app depends on its support for accessibility focus.

Download `install-release.sh` from a published GitHub release, then run:

```sh
bash install-release.sh
```

The downloader verifies SHA256SUMS and retains downloaded release directories.
Rust is not required. Set `FOCUS_ANCHOR_VERSION=vX.Y.Z` to select a version or
`FOCUS_ANCHOR_REPO=owner/focus-anchor` to use a fork. Release assets become available
when a maintainer publishes a `v*` tag with the workflow enabled.

Both `focus-anchor` and `achor` start the same native application.

```sh
focus-anchor                 # HUD and companion controls
focus-anchor --queue         # Today / Inbox / Done / Activity / Calendar / Settings
focus-anchor --capture       # Quick capture
focus-anchor --sela          # Urgent interruption
focus-anchor --agents        # Agent sessions
focus-anchor --calendar      # Tasks by date
focus-anchor --no-pet        # Full task manager (legacy CLI alias)
focus-anchor --status        # Current task
focus-anchor --week          # Completed tasks this week
focus-anchor --export today  # Markdown: today, week, or all
```

## Task images

Click **Notes** in New task or Edit task and paste an image with **Ctrl+V**. Text and image previews share the same Notes area; there are no separate image-upload controls. PNG, JPEG, and WebP are supported, up to six images of 10 MB each. Click a thumbnail to view it and use Remove to discard it. Plain-text paste still works normally. Ctrl+Enter saves the task. Images are saved with the task; Cancel leaves the saved attachments unchanged. Images stay in the SQLite database and its backups, without external file paths to maintain.

## Agent activity

The companion starts with its thread tray collapsed. A compact Working / Needs input summary remains visible while agents are active. Click the summary or Activity to open up to three active agent rows with provider
icons, state, and the latest public action. Click again to collapse, or choose
View all for the searchable Activity tab. An empty tray uses one compact row with “No active agents” and All activity, without a duplicate title or zero count. Hovering does not open or resize it.
Working uses a small fixed-width character animation; `[?]` needs input and `[!]` failed stay still. Only one primary visible indicator animates. Native Linux reuses its existing UI tick and returns to a one-second idle tick when no animation is visible; the web UI uses CSS and pauses offscreen or hidden. Settings → Animate working indicator disables motion, and desktop/reduced-motion preferences preserve a static `[>]` state. Accessible names stay stable while animation frames change. Keyboard Tab, Enter/Space, Ctrl+1, Ctrl+2, and Escape work without hover-only navigation. Labels and controls in the native Linux app use English.

- **BB:** install `bb-plugin-focus-anchor` on the BB server. Configure its
  `hostName` and `statePath` settings to write the desktop cache (default
  `~/.cache/focus-anchor-bb.json`). `FOCUS_ANCHOR_BB_STATE` overrides the reader.
  The optional bridge uses TypeScript because it runs in BB's plugin SDK.
- **Codex:** reads bounded tails of recent local session logs. Only public
  lifecycle events and summaries are shown. Sessions with stale activity are
  marked unknown instead of assumed to be running.
- **Claude:** use Settings → Claude hooks, or run
  `focus-anchor --setup-claude-hooks`. This explicitly adds status hooks while
  preserving existing Claude settings and saves a backup first. Compatible
  `~/.claude-pet/events.jsonl` logs are also read. Hooks record only bounded public
  event fields, not tool inputs or responses.

BB thread opening requires a working local `bb` CLI connected to the relevant
project/server. A stale or temporarily incomplete bridge snapshot is retained
with an unknown status after its heartbeat expires.

## Windows

The upstream Rust/Tauri application from PR #2 in `app/` is retained. Its companion uses the same package parser and session readers as Linux, with the same on-demand activity tray and preview picker. Download `focus-anchor-windows-x86_64-setup.exe` from GitHub Releases, or use `install.ps1` to download and launch
the latest published Windows installer. `-Installer PATH` uses a local installer.
The legacy Python/Qt implementation and Python installer have been removed.
The Linux native GTK app and Windows Tauri app share the existing database schema;
their desktop UI implementations remain separate.

## Build and check

Requires Rust 1.88+, a C compiler, pkg-config, and GTK 3 development libraries.
SQLite is bundled into the binary.

```sh
sudo apt install build-essential pkg-config libgtk-3-dev webp-pixbuf-loader xvfb
cargo build --locked --release -j 1
./install.sh
cargo fmt --check
cargo test --locked -j 1
cargo clippy --locked --all-targets -- -D warnings
node tests/test_bridge_summary.mjs
xvfb-run -a target/release/focus-anchor --self-test-ui /tmp/focus-anchor-ui
scripts/package-release.sh
bash tests/release.sh
```

The UI check uses an isolated database/configuration and generated test sprites;
it does not modify tasks in your normal profile. It saves a JSON
report and screenshots. The CI runs the checks, builds a Linux x86_64 bundle,
and publishes checksummed assets only on `v*` tags.

The compact navigation follows the [WAI disclosure pattern](https://www.w3.org/WAI/ARIA/apg/patterns/disclosure/), while the localized progress feedback follows [Carbon inline loading guidance](https://www.carbondesignsystem.com/building-blocks/core/components/inline-loading/guidelines). Motion can be disabled in accordance with [WAI pause/stop guidance](https://www.w3.org/WAI/WCAG22/Understanding/pause-stop-hide.html).

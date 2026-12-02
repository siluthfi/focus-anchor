"""GTK3 desktop application for Focus Anchor."""

from __future__ import annotations

from datetime import datetime
from pathlib import Path
import time
from typing import Optional

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("GdkX11", "3.0")
from gi.repository import Gdk, GdkX11, GLib, Gtk, Pango  # noqa: E402

from .bb_monitor import (  # noqa: E402
    BBMonitor,
    BBMonitorSnapshot,
    find_bb_window_id,
    open_bb_thread,
)
from .db import Task, TaskStore, extract_thread_id  # noqa: E402
from .guard import DetourGuard, GuardConfig  # noqa: E402
from .ipc import IPCServer  # noqa: E402
from .pet import PetCompanionWindow, StackCardItem, discover_pets  # noqa: E402
from .styles import APP_CSS  # noqa: E402
from .x11 import activate_window, get_active_window  # noqa: E402


def _fmt_mmss(seconds: int) -> str:
    seconds = max(0, int(seconds))
    m, s = divmod(seconds, 60)
    return f"{m:02d}:{s:02d}"


def _window_xid(win: Optional[Gtk.Window]) -> Optional[int]:
    if win is None:
        return None
    gdk_win = win.get_window()
    if gdk_win is None:
        return None
    try:
        return int(gdk_win.get_xid())
    except AttributeError:
        return None


class FocusAnchorApp:
    def __init__(self, initial_action: Optional[str] = None) -> None:
        self.store = TaskStore()
        self.guard = DetourGuard(self._load_guard_config())
        self.ipc = IPCServer(self._on_ipc_command)

        self.focus_running: bool = False
        self.timebox_remaining: int = self.store.get_int_setting("timebox_minutes", 25) * 60
        self._last_tick_ts: float = time.monotonic()
        self._banner_message: str = ""
        self._banner_until: float = 0.0

        self.hud_win: Optional[Gtk.Window] = None
        self.queue_win: Optional[Gtk.Window] = None
        self.capture_win: Optional[Gtk.Window] = None
        self.overlay_win: Optional[Gtk.Window] = None
        self.timebox_win: Optional[Gtk.Window] = None
        self.pet: Optional[PetCompanionWindow] = None
        self._bb_snapshot = BBMonitorSnapshot(
            active=(), newly_finished=(), newly_errored=(), recent_finished=(), available=False
        )

        self._install_css()
        self._build_hud()
        self._init_pet_and_bb_monitor()
        self.ipc.start()

        GLib.timeout_add(1000, self._on_tick)

        if initial_action == "capture":
            GLib.idle_add(self.open_capture_dialog, False)
        elif initial_action == "queue":
            GLib.idle_add(self.open_queue_window)

    def _install_css(self) -> None:
        provider = Gtk.CssProvider()
        provider.load_from_data(APP_CSS.encode("utf-8"))
        screen = Gdk.Screen.get_default()
        if screen is not None:
            Gtk.StyleContext.add_provider_for_screen(
                screen, provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
            )

    def _load_guard_config(self) -> GuardConfig:
        return GuardConfig(
            enabled=self.store.get_bool_setting("guard_enabled"),
            chat_detour_seconds=self.store.get_int_setting("chat_detour_seconds", 120),
            entertainment_detour_seconds=self.store.get_int_setting(
                "entertainment_detour_seconds", 20
            ),
            chat_keywords=tuple(self.store.get_keywords("chat_keywords")),
            entertainment_keywords=tuple(self.store.get_keywords("entertainment_keywords")),
        )

    def _own_window_ids(self) -> set[int]:
        ids: set[int] = set()
        for win in (
            self.hud_win,
            self.queue_win,
            self.capture_win,
            self.overlay_win,
            self.timebox_win,
        ):
            xid = _window_xid(win)
            if xid:
                ids.add(xid)
        if self.pet is not None:
            ids.update(self.pet.window_xids())
        return ids

    # =========================================================================
    # Companion Pet & BB Thread Monitor
    # =========================================================================

    def _init_pet_and_bb_monitor(self) -> None:
        pet_id = self.store.get_setting("pet_id")
        self.pet = PetCompanionWindow(
            pet_id=pet_id,
            on_select_pet=lambda pid: self.store.set_setting("pet_id", pid),
            on_open_bb=self._focus_bb_window,
            on_hide_requested=self._toggle_pet_visibility,
            get_status_summary=self._format_pet_status_summary,
        )
        if self.store.get_bool_setting("pet_enabled") and self.pet.frames is not None:
            self.pet.show()

        self.bb_monitor = BBMonitor(
            on_snapshot=lambda snap: GLib.idle_add(self._on_bb_snapshot, snap),
            interval_seconds=1.0,
        )
        self.bb_monitor.enabled = self.store.get_bool_setting("bb_monitor_enabled")
        self.bb_monitor.start()

    def _toggle_pet_visibility(self, *_) -> None:
        if self.pet is None or self.pet.frames is None:
            self._flash_banner("Tidak ada pet di ~/.codex/pets/", 4.0)
            return
        if self.pet.is_visible():
            self.pet.hide()
            self.store.set_setting("pet_enabled", "0")
        else:
            self.pet.show()
            self.store.set_setting("pet_enabled", "1")
            self.pet.trigger_reaction("waving", self._format_pet_status_summary(), 2.5, 6.0)

    def _focus_bb_window(self, thread_id: Optional[str] = None) -> None:
        if thread_id:
            open_bb_thread(thread_id)
        win_id = find_bb_window_id()
        if win_id and activate_window(win_id):
            self._flash_banner(
                "↩ Membuka thread di BB" if thread_id else "↩ Fokus ke jendela BB", 3.0
            )
        elif thread_id:
            self._flash_banner("↩ Mengarahkan BB ke thread", 3.0)
        else:
            self._flash_banner("Jendela GetBB tidak ditemukan", 3.0)

    def _format_pet_status_summary(self) -> str:
        lines: list[str] = []
        active_bb = self._bb_snapshot.active
        if active_bb:
            lines.append(f"⚙ BB sedang jalan ({len(active_bb)}):")
            for t in active_bb[:3]:
                lines.append(f"  • {t.title[:44]}")
        else:
            lines.append("✓ Tidak ada thread BB yang berjalan.")

        if self._bb_snapshot.recent_finished:
            lines.append("")
            lines.append("Baru selesai:")
            for t in self._bb_snapshot.recent_finished[:3]:
                lines.append(f"  ✓ {t.title[:44]}")

        active_task = self.store.get_active_task()
        if active_task:
            lines.append("")
            lines.append(f"Fokus #1: {active_task.title[:44]}")
        return "\n".join(lines)

    def _on_bb_snapshot(self, snap: BBMonitorSnapshot) -> bool:
        self._bb_snapshot = snap
        self._sync_pet_base_state()
        if self.pet is not None:
            def _sub_for(tid: str, fallback: str) -> str:
                linked = self.store.find_task_for_thread(tid)
                if linked is not None:
                    return f"Task: {linked.title[:26]} · {fallback}"
                return f"{fallback} · klik untuk buka thread"

            running_items = [
                StackCardItem(
                    key=f"run:{t.id}",
                    kind="running",
                    title=t.title,
                    subtitle=_sub_for(t.id, "BB berjalan"),
                    dismissible=False,
                    opens_bb=True,
                    thread_id=t.id,
                )
                for t in snap.active
            ]
            self.pet.set_running_threads(running_items)

            for t in snap.newly_finished:
                self.pet.push_notice(
                    StackCardItem(
                        key=f"done:{t.id}",
                        kind="done",
                        title=t.title,
                        subtitle=_sub_for(t.id, "BB selesai"),
                        dismissible=True,
                        opens_bb=True,
                        thread_id=t.id,
                    ),
                    reaction_state="jumping",
                    reaction_seconds=6.0,
                )
            for t in snap.newly_errored:
                self.pet.push_notice(
                    StackCardItem(
                        key=f"err:{t.id}",
                        kind="error",
                        title=t.title,
                        subtitle=_sub_for(t.id, "BB error"),
                        dismissible=True,
                        opens_bb=True,
                        thread_id=t.id,
                    ),
                    reaction_state="failed",
                    reaction_seconds=6.0,
                )
        return False

    def _sync_pet_base_state(self, detour_category: str = "") -> None:
        if self.pet is None:
            return
        if detour_category == "entertainment":
            self.pet.set_base_state("failed")
        elif detour_category == "chat":
            self.pet.set_base_state("waiting")
        elif self._bb_snapshot.active or self.focus_running:
            self.pet.set_base_state("running")
        else:
            self.pet.set_base_state("idle")

    def _on_ipc_command(self, cmd: str) -> None:
        verb = cmd.strip().upper()
        if verb == "CAPTURE":
            GLib.idle_add(self.open_capture_dialog, False)
        elif verb == "SELA":
            GLib.idle_add(self.open_capture_dialog, True)
        elif verb == "QUEUE":
            GLib.idle_add(self.open_queue_window)
        elif verb == "SHOW":
            GLib.idle_add(self._present_hud)

    def _present_hud(self) -> None:
        if self.hud_win:
            self.hud_win.present()

    def _flash_banner(self, message: str, duration: float = 5.0) -> None:
        self._banner_message = message
        self._banner_until = time.monotonic() + duration
        self.refresh_hud()

    # =========================================================================
    # Mini HUD (Always-on-Top Anchor)
    # =========================================================================

    def _build_hud(self) -> None:
        win = Gtk.Window(title="Focus Anchor")
        win.set_decorated(False)
        win.set_keep_above(True)
        win.set_skip_taskbar_hint(True)
        win.set_skip_pager_hint(True)
        win.set_resizable(False)
        win.set_type_hint(Gdk.WindowTypeHint.UTILITY)
        win.set_app_paintable(False)
        win.stick()
        win.connect("destroy", self._on_quit)

        # Manual drag so DOCK window stays out of GNOME Overview while remaining draggable
        self._hud_dragging = False
        self._hud_press_x = 0.0
        self._hud_press_y = 0.0
        self._hud_win_x = 0
        self._hud_win_y = 0
        win.add_events(
            Gdk.EventMask.BUTTON_PRESS_MASK
            | Gdk.EventMask.BUTTON_RELEASE_MASK
            | Gdk.EventMask.BUTTON1_MOTION_MASK
        )
        win.connect("button-press-event", self._on_hud_drag_press)
        win.connect("motion-notify-event", self._on_hud_drag_motion)
        win.connect("button-release-event", self._on_hud_drag_release)

        self.hud_shell = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.hud_shell.get_style_context().add_class("hud-shell")
        win.add(self.hud_shell)

        # Row 1: Task title + stack badge + timer
        top_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        self.hud_shell.pack_start(top_row, False, False, 0)

        self.hud_title_lbl = Gtk.Label(xalign=0)
        self.hud_title_lbl.get_style_context().add_class("hud-title")
        self.hud_title_lbl.set_ellipsize(Pango.EllipsizeMode.END)
        self.hud_title_lbl.set_max_width_chars(34)
        top_row.pack_start(self.hud_title_lbl, True, True, 0)

        self.hud_stack_lbl = Gtk.Label()
        self.hud_stack_lbl.get_style_context().add_class("badge-stack")
        top_row.pack_start(self.hud_stack_lbl, False, False, 0)

        self.hud_timer_lbl = Gtk.Label(label="25:00")
        self.hud_timer_lbl.get_style_context().add_class("hud-timer")
        top_row.pack_end(self.hud_timer_lbl, False, False, 0)

        # Row 2: Next-step breadcrumb (clickable to edit) + flash banner
        self.hud_step_btn = Gtk.Button()
        self.hud_step_btn.set_relief(Gtk.ReliefStyle.NONE)
        self.hud_step_btn.get_style_context().add_class("fa-btn-ghost")
        self.hud_step_btn.set_halign(Gtk.Align.START)
        self.hud_step_lbl = Gtk.Label(xalign=0)
        self.hud_step_lbl.get_style_context().add_class("hud-step")
        self.hud_step_lbl.set_ellipsize(Pango.EllipsizeMode.END)
        self.hud_step_lbl.set_max_width_chars(44)
        self.hud_step_btn.add(self.hud_step_lbl)
        self.hud_step_btn.connect("clicked", lambda *_: self.open_quick_step_edit())
        self.hud_shell.pack_start(self.hud_step_btn, False, False, 0)

        self.hud_banner_lbl = Gtk.Label(xalign=0)
        self.hud_banner_lbl.get_style_context().add_class("hud-status-banner")
        self.hud_shell.pack_start(self.hud_banner_lbl, False, False, 0)

        # Row 3: Action buttons
        btn_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self.hud_shell.pack_start(btn_row, False, False, 0)

        self.btn_toggle_focus = self._make_btn("▶ Mulai", "fa-btn-primary", self._toggle_focus)
        btn_row.pack_start(self.btn_toggle_focus, False, False, 0)

        self.btn_done = self._make_btn("✓ Done", "fa-btn-done", self._complete_active_task)
        btn_row.pack_start(self.btn_done, False, False, 0)

        self.btn_sela = self._make_btn("⚡ Sela", "fa-btn-warn", lambda *_: self.open_capture_dialog(True))
        self.btn_sela.set_tooltip_text("Parkir task ini sementara, kerjakan support urgent")
        btn_row.pack_start(self.btn_sela, False, False, 0)

        self.btn_return = self._make_btn("↩ Balik", "fa-btn", self._return_to_work_window)
        self.btn_return.set_tooltip_text("Kembali ke window kerja terakhir")
        btn_row.pack_start(self.btn_return, False, False, 0)

        self.btn_hud_threads = self._make_btn("🔗 0", "fa-btn", self._on_hud_threads_click)
        self.btn_hud_threads.set_tooltip_text("Buka thread BB yang terhubung ke task #1")
        btn_row.pack_start(self.btn_hud_threads, False, False, 0)

        self.btn_hud_subtasks = self._make_btn("☑", "fa-btn", self._on_hud_subtasks_click)
        self.btn_hud_subtasks.set_tooltip_text("Subtask untuk task #1 (checklist / tambah cepat)")
        btn_row.pack_start(self.btn_hud_subtasks, False, False, 0)

        self.btn_queue = self._make_btn("☰ Antrean", "fa-btn", lambda *_: self.open_queue_window())
        btn_row.pack_start(self.btn_queue, False, False, 0)

        self.btn_add = self._make_btn("+", "fa-btn", lambda *_: self.open_capture_dialog(False))
        self.btn_add.set_tooltip_text("Tambah task cepat")
        btn_row.pack_start(self.btn_add, False, False, 0)

        self.btn_pet = self._make_btn("🐾", "fa-btn", self._toggle_pet_visibility)
        self.btn_pet.set_tooltip_text("Tampilkan / sembunyikan Companion Pet")
        btn_row.pack_start(self.btn_pet, False, False, 0)

        self.hud_win = win
        win.show_all()
        self.refresh_hud()
        GLib.idle_add(self._position_hud_top_right)

    def _position_hud_top_right(self) -> bool:
        if not self.hud_win:
            return False
        display = Gdk.Display.get_default()
        if display:
            monitor = display.get_primary_monitor() or display.get_monitor(0)
            if monitor:
                geom = monitor.get_workarea()
                alloc = self.hud_win.get_allocation()
                w = max(alloc.width, 380)
                x = geom.x + geom.width - w - 20
                y = geom.y + 18
                self.hud_win.move(x, y)
        return False

    def _on_hud_drag_press(self, widget: Gtk.Window, event: Gdk.EventButton) -> bool:
        if event.button == 1 and event.type == Gdk.EventType.BUTTON_PRESS:
            widget.begin_move_drag(event.button, int(event.x_root), int(event.y_root), event.time)
            return True
        return False

    def _on_hud_drag_motion(self, _widget: Gtk.Window, _event: Gdk.EventMotion) -> bool:
        return False

    def _on_hud_drag_release(self, _widget: Gtk.Window, _event: Gdk.EventButton) -> bool:
        return False

    @staticmethod
    def _make_btn(label: str, css_class: str, callback) -> Gtk.Button:
        btn = Gtk.Button(label=label)
        btn.get_style_context().add_class(css_class)
        btn.connect("clicked", callback)
        return btn

    def refresh_hud(self, detour_label: Optional[str] = None, detour_kind: str = "") -> None:
        if not self.hud_win:
            return
        active = self.store.get_active_task()
        stack_depth = self.store.interrupt_stack_depth()

        if active is None:
            self.hud_title_lbl.set_text("Belum ada task Hari Ini")
            self.hud_title_lbl.set_tooltip_text("Klik + untuk tambah task cepat")
            self.hud_step_btn.hide()
            self.btn_done.set_sensitive(False)
            self.btn_sela.set_sensitive(False)
        else:
            prefix = f"[{active.due_time}] " if active.due_time else ""
            self.hud_title_lbl.set_text(f"#1 {prefix}{active.title}")
            tip = f"{active.title}\n\n{active.description}" if active.description else active.title
            self.hud_title_lbl.set_tooltip_text(tip)
            self.btn_done.set_sensitive(True)
            self.btn_sela.set_sensitive(True)

            subs = self.store.list_subtasks(active.id)
            open_subs = [s for s in subs if not s.is_done]
            done_subs_count = len(subs) - len(open_subs)

            if active.next_step:
                self.hud_step_lbl.set_text(f"→ {active.next_step}")
                self.hud_step_btn.show()
            elif open_subs:
                self.hud_step_lbl.set_text(
                    f"☐ {open_subs[0].title}  ({done_subs_count}/{len(subs)})"
                )
                self.hud_step_btn.show()
            elif active.kind == "major":
                self.hud_step_lbl.set_text("→ + tulis langkah 15 menit berikutnya…")
                self.hud_step_btn.show()
            else:
                self.hud_step_btn.hide()

        if stack_depth > 0:
            self.hud_stack_lbl.set_text(f"+{stack_depth} tertunda")
            self.hud_stack_lbl.show()
        else:
            self.hud_stack_lbl.hide()

        # Timer / detour styling
        t_ctx = self.hud_timer_lbl.get_style_context()
        s_ctx = self.hud_shell.get_style_context()
        for cls in ("paused", "detour", "danger"):
            t_ctx.remove_class(cls)
        for cls in ("detour-chat", "detour-entertainment"):
            s_ctx.remove_class(cls)

        if detour_label:
            self.hud_timer_lbl.set_text(detour_label)
            if detour_kind == "entertainment":
                t_ctx.add_class("danger")
                s_ctx.add_class("detour-entertainment")
            else:
                t_ctx.add_class("detour")
                s_ctx.add_class("detour-chat")
        else:
            self.hud_timer_lbl.set_text(_fmt_mmss(self.timebox_remaining))
            if not self.focus_running:
                t_ctx.add_class("paused")

        self.btn_toggle_focus.set_label("⏸ Jeda" if self.focus_running else "▶ Mulai")

        # Return button state
        work_win_id = self._resolve_return_window_id(active)
        self.btn_return.set_sensitive(work_win_id is not None)

        if self._banner_message and time.monotonic() < self._banner_until:
            self.hud_banner_lbl.set_text(self._banner_message)
            self.hud_banner_lbl.show()
        else:
            self._banner_message = ""
            self.hud_banner_lbl.hide()

        # Linked BB threads button on HUD for active task #1
        links = self.store.list_task_threads(active.id) if active is not None else []
        if links:
            self.btn_hud_threads.set_label(f"🔗 {len(links)}")
            self.btn_hud_threads.show()
        else:
            self.btn_hud_threads.hide()

        # Subtasks quick button on HUD for active task #1
        if active is not None:
            subs = self.store.list_subtasks(active.id)
            if subs:
                done_cnt = sum(1 for s in subs if s.is_done)
                self.btn_hud_subtasks.set_label(f"☑ {done_cnt}/{len(subs)}")
            else:
                self.btn_hud_subtasks.set_label("☑+")
            self.btn_hud_subtasks.set_sensitive(True)
            self.btn_hud_subtasks.show()
        else:
            self.btn_hud_subtasks.hide()

    def _on_hud_subtasks_click(self, widget: Gtk.Button) -> None:
        active = self.store.get_active_task()
        if active is None:
            return
        subs = self.store.list_subtasks(active.id)
        if not subs:
            self.open_add_subtask_dialog(active)
            return
        menu = Gtk.Menu()
        for st in subs:
            prefix = "☑ " if st.is_done else "☐ "
            item = Gtk.MenuItem(label=f"{prefix}{st.title[:46]}")
            item.connect(
                "activate",
                lambda *_, sid=st.id: (
                    self.store.toggle_subtask(sid),
                    self.refresh_hud(),
                    self._refresh_queue_if_open(),
                ),
            )
            menu.append(item)
        menu.append(Gtk.SeparatorMenuItem())
        add_item = Gtk.MenuItem(label="+ Tambah Subtask…")
        add_item.connect("activate", lambda *_, t=active: self.open_add_subtask_dialog(t))
        menu.append(add_item)
        menu.show_all()
        menu.popup_at_widget(widget, Gdk.Gravity.SOUTH_WEST, Gdk.Gravity.NORTH_WEST, None)

    def _on_hud_threads_click(self, widget: Gtk.Button) -> None:
        active = self.store.get_active_task()
        if active is None:
            return
        links = self.store.list_task_threads(active.id)
        if not links:
            self.open_link_thread_dialog(active)
            return
        if len(links) == 1:
            self._focus_bb_window(links[0].thread_id)
            return
        menu = Gtk.Menu()
        for lk in links:
            item = Gtk.MenuItem(label=f"🔗 {lk.thread_title[:46]}")
            item.connect("activate", lambda *_, tid=lk.thread_id: self._focus_bb_window(tid))
            menu.append(item)
        menu.append(Gtk.SeparatorMenuItem())
        add_item = Gtk.MenuItem(label="+ Tambah Thread BB…")
        add_item.connect("activate", lambda *_, t=active: self.open_link_thread_dialog(t))
        menu.append(add_item)
        menu.show_all()
        menu.popup_at_widget(widget, Gdk.Gravity.SOUTH_WEST, Gdk.Gravity.NORTH_WEST, None)

    def _resolve_return_window_id(self, active: Optional[Task]) -> Optional[int]:
        if active and active.last_work_window_id:
            return active.last_work_window_id
        if self.guard.last_work_window:
            return self.guard.last_work_window.window_id
        return None

    # =========================================================================
    # Core Actions & 1-Second Tick Loop
    # =========================================================================

    def _toggle_focus(self, *_) -> None:
        if not self.focus_running:
            if self.store.get_active_task() is None:
                self.open_capture_dialog(False)
                return
            if self.timebox_remaining <= 0:
                self.timebox_remaining = self.store.get_int_setting("timebox_minutes", 25) * 60
            self.focus_running = True
            self._last_tick_ts = time.monotonic()
            self.guard.reset_detour()
        else:
            self.focus_running = False
            self.guard.reset_detour()
        self.refresh_hud()

    def _complete_active_task(self, *_) -> None:
        active = self.store.get_active_task()
        if active is None:
            return
        done_task, resumed = self.store.complete_task(active.id)
        self.timebox_remaining = self.store.get_int_setting("timebox_minutes", 25) * 60
        self.guard.reset_detour()
        if resumed:
            self._flash_banner(f"✓ Selesai. Kembali ke: {resumed.title}", 7.0)
        else:
            nxt = self.store.get_active_task()
            if nxt:
                self._flash_banner(f"✓ Selesai! Lanjut #1: {nxt.title}", 5.0)
            else:
                self.focus_running = False
                self._flash_banner("✓ Semua task Hari Ini selesai!", 6.0)
        if self.pet and self.pet.is_visible():
            self.pet.trigger_reaction(
                "jumping",
                f"✓ Task selesai:\n{active.title[:42]}",
                duration_seconds=4.0,
                bubble_seconds=6.0,
                bubble_style="done",
            )
        self._sync_pet_base_state()
        self.refresh_hud()
        self._refresh_queue_if_open()
        if done_task is not None:
            GLib.idle_add(self.open_done_notes_dialog, done_task, True)

    def _return_to_work_window(self, *_) -> None:
        active = self.store.get_active_task()
        win_id = self._resolve_return_window_id(active)
        if self.overlay_win:
            self.overlay_win.destroy()
            self.overlay_win = None
        self.guard.reset_detour()
        if win_id and activate_window(win_id):
            self._flash_banner("↩ Kembali ke window kerja", 3.0)
        else:
            self._flash_banner("Window kerja sebelumnya tidak ditemukan", 3.0)
        self.refresh_hud()

    def _on_tick(self) -> bool:
        now = time.monotonic()
        dt = max(0.0, now - self._last_tick_ts)
        self._last_tick_ts = now

        # Countdown timebox
        if self.focus_running:
            self.timebox_remaining = max(0, int(round(self.timebox_remaining - dt)))
            if self.timebox_remaining == 0:
                self.focus_running = False
                self.guard.reset_detour()
                self.refresh_hud()
                self.open_timebox_dialog()
                return True

        # X11 active window polling + detour guard
        active_win = get_active_window()
        result = self.guard.tick(
            now=now,
            active_window=active_win,
            own_window_ids=self._own_window_ids(),
            focus_session_active=self.focus_running,
        )

        if result.state == "work" and result.window is not None:
            active_task = self.store.get_active_task()
            if active_task and (
                result.work_window_changed
                or active_task.last_work_window_id != result.window.window_id
            ):
                self.store.set_task_work_window(
                    active_task.id, result.window.window_id, result.window.title
                )
            if self.overlay_win:
                self.overlay_win.destroy()
                self.overlay_win = None
            self._sync_pet_base_state()
            self.refresh_hud()
        elif result.state == "detour":
            tag = "CHAT" if result.category == "chat" else "HIBURAN"
            self._sync_pet_base_state(detour_category=result.category)
            self.refresh_hud(
                detour_label=f"{tag} {_fmt_mmss(result.remaining_seconds)}",
                detour_kind=result.category,
            )
        elif result.state == "snoozed":
            self._sync_pet_base_state(detour_category="chat")
            self.refresh_hud(
                detour_label=f"+{_fmt_mmss(result.remaining_seconds)}",
                detour_kind="chat",
            )
        elif result.state == "trigger_overlay":
            self._sync_pet_base_state(detour_category=result.category)
            self.refresh_hud(
                detour_label="BALIK KERJA",
                detour_kind=result.category,
            )
            self.open_detour_overlay(result.category, result.matched_keyword, result.elapsed_seconds)
        else:
            self._sync_pet_base_state()
            self.refresh_hud()

        return True

    # =========================================================================
    # Quick Edit Next Step (Inline Dialog)
    # =========================================================================

    def open_quick_step_edit(self) -> None:
        active = self.store.get_active_task()
        if active is None:
            return
        dlg = Gtk.Dialog(
            title="Langkah Berikutnya",
            transient_for=self.hud_win,
            flags=Gtk.DialogFlags.MODAL,
        )
        dlg.set_default_size(440, 140)
        box = dlg.get_content_area()
        box.set_border_width(18)
        box.set_spacing(10)

        lbl = Gtk.Label(label=f"Langkah 15 menit berikutnya untuk: {active.title}", xalign=0)
        lbl.set_line_wrap(True)
        box.pack_start(lbl, False, False, 0)

        entry = Gtk.Entry()
        entry.set_text(active.next_step)
        entry.set_placeholder_text("Mis: Cek log error migration tabel X")
        entry.set_activates_default(True)
        box.pack_start(entry, False, False, 0)

        dlg.add_button("Batal", Gtk.ResponseType.CANCEL)
        save_btn = dlg.add_button("Simpan", Gtk.ResponseType.OK)
        save_btn.get_style_context().add_class("fa-btn-primary")
        dlg.set_default_response(Gtk.ResponseType.OK)

        dlg.show_all()
        if dlg.run() == Gtk.ResponseType.OK:
            self.store.update_task(active.id, next_step=entry.get_text())
            self.refresh_hud()
            self._refresh_queue_if_open()
        dlg.destroy()

    # =========================================================================
    # Quick Capture / Sela Dialog
    # =========================================================================

    def open_capture_dialog(self, sela_mode: bool = False) -> None:
        if self.capture_win:
            self.capture_win.destroy()
            self.capture_win = None

        win = Gtk.Window(title="Sela Urgent" if sela_mode else "Tambah Task Cepat")
        win.set_position(Gtk.WindowPosition.CENTER)
        win.set_keep_above(True)
        win.set_default_size(500, 220)
        win.set_resizable(False)
        win.connect("destroy", lambda *_: setattr(self, "capture_win", None))

        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        root.set_border_width(20)
        win.add(root)

        heading = Gtk.Label(
            label="⚡ Sela Tugas Urgent (Task sekarang diparkir otomatis)"
            if sela_mode
            else "+ Tangkap Task Cepat",
            xalign=0,
        )
        heading.get_style_context().add_class("section-title")
        root.pack_start(heading, False, False, 0)

        title_entry = Gtk.Entry()
        title_entry.set_placeholder_text("Judul singkat task… (Enter = simpan)")
        root.pack_start(title_entry, False, False, 0)

        desc_lbl = Gtk.Label(label="Deskripsi (opsional — biar judul tetap singkat):", xalign=0)
        desc_lbl.get_style_context().add_class("muted-text")
        root.pack_start(desc_lbl, False, False, 0)

        desc_sc = Gtk.ScrolledWindow()
        desc_sc.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        desc_sc.set_min_content_height(68)
        desc_sc.get_style_context().add_class("desc-frame")
        desc_view = Gtk.TextView()
        desc_view.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
        desc_sc.add(desc_view)
        root.pack_start(desc_sc, False, False, 0)

        # Kind + Due time + Bucket row
        meta_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        root.pack_start(meta_row, False, False, 0)

        rb_support = Gtk.RadioButton.new_with_label(None, "Support (cepat)")
        rb_major = Gtk.RadioButton.new_with_label_from_widget(rb_support, "Major (besar)")
        meta_row.pack_start(rb_support, False, False, 0)
        meta_row.pack_start(rb_major, False, False, 0)

        due_entry = Gtk.Entry()
        due_entry.set_placeholder_text("Jam (opsional, mis 14:00)")
        due_entry.set_width_chars(18)
        meta_row.pack_end(due_entry, False, False, 0)

        # Next step (shown for Major)
        step_entry = Gtk.Entry()
        step_entry.set_placeholder_text("Langkah kecil pertama (15 menit), opsional…")
        root.pack_start(step_entry, False, False, 0)

        def on_kind_toggled(*_):
            step_entry.set_visible(rb_major.get_active())

        rb_major.connect("toggled", on_kind_toggled)

        # Destination checkbox (hidden in sela mode)
        inbox_chk = Gtk.CheckButton(label="Simpan ke Inbox saja (jangan tampil di Hari Ini)")
        if not sela_mode:
            root.pack_start(inbox_chk, False, False, 0)

        # Footer buttons
        btn_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        root.pack_end(btn_row, False, False, 0)

        hint_lbl = Gtk.Label(label="Esc: batal · Shift+Enter: langsung Sela", xalign=0)
        hint_lbl.get_style_context().add_class("muted-text")
        btn_row.pack_start(hint_lbl, True, True, 0)

        def _get_desc() -> str:
            buf = desc_view.get_buffer()
            return buf.get_text(buf.get_start_iter(), buf.get_end_iter(), True).strip()

        def commit(force_sela: bool) -> None:
            text = title_entry.get_text().strip()
            if not text:
                return
            kind = "major" if rb_major.get_active() else "support"
            step = step_entry.get_text().strip()
            due = due_entry.get_text().strip()
            desc = _get_desc()
            if force_sela or sela_mode:
                new_t, prev_t = self.store.interrupt_with_new_task(
                    title=text, kind=kind, next_step=step, due_time=due, description=desc
                )
                self.timebox_remaining = self.store.get_int_setting("timebox_minutes", 25) * 60
                self.focus_running = True
                self.guard.reset_detour()
                msg = (
                    f"⚡ Sela aktif: {new_t.title} ('{prev_t.title}' diparkir)"
                    if prev_t
                    else f"▶ Mulai: {new_t.title}"
                )
                self._flash_banner(msg, 5.0)
            else:
                bucket = "inbox" if inbox_chk.get_active() else "today"
                t = self.store.add_task(
                    title=text, kind=kind, next_step=step, bucket=bucket, due_time=due, description=desc
                )
                self._flash_banner(
                    f"+ Masuk {'Inbox' if bucket == 'inbox' else 'Hari Ini'}: {t.title}", 4.0
                )
            win.destroy()
            self.refresh_hud()
            self._refresh_queue_if_open()

        btn_cancel = self._make_btn("Batal", "fa-btn", lambda *_: win.destroy())
        btn_row.pack_end(btn_cancel, False, False, 0)

        if not sela_mode:
            btn_sela_now = self._make_btn("⚡ Sela Sekarang", "fa-btn-warn", lambda *_: commit(True))
            btn_row.pack_end(btn_sela_now, False, False, 0)

        btn_save = self._make_btn(
            "⚡ Mulai Sela" if sela_mode else "Simpan",
            "fa-btn-primary",
            lambda *_: commit(sela_mode),
        )
        btn_row.pack_end(btn_save, False, False, 0)

        def on_key(_w, ev: Gdk.EventKey) -> bool:
            if ev.keyval == Gdk.KEY_Escape:
                win.destroy()
                return True
            if ev.keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter):
                # Allow Enter to create newlines inside the multi-line description box
                if desc_view.has_focus() and not (ev.state & Gdk.ModifierType.CONTROL_MASK):
                    return False
                shift = bool(ev.state & Gdk.ModifierType.SHIFT_MASK)
                commit(force_sela=shift or sela_mode)
                return True
            return False

        win.connect("key-press-event", on_key)
        self.capture_win = win
        win.show_all()
        step_entry.set_visible(False)
        title_entry.grab_focus()
        win.present()

    # =========================================================================
    # Detour Overlay (Soft Interrupt)
    # =========================================================================

    def open_detour_overlay(self, category: str, matched_keyword: str, elapsed: int) -> None:
        if self.overlay_win:
            self.overlay_win.present()
            return

        active = self.store.get_active_task()
        win = Gtk.Window(title="Focus Anchor — Pengingat Fokus")
        win.set_decorated(False)
        win.set_position(Gtk.WindowPosition.CENTER)
        win.set_keep_above(True)
        win.set_default_size(480, 230)
        win.set_resizable(False)
        win.stick()
        win.connect("destroy", lambda *_: setattr(self, "overlay_win", None))

        shell = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=16)
        shell.get_style_context().add_class("overlay-shell")
        if category == "entertainment":
            shell.get_style_context().add_class("entertainment")
        win.add(shell)

        app_name = matched_keyword.upper() if matched_keyword else ("CHAT" if category == "chat" else "HIBURAN")
        if category == "chat":
            mins = max(1, round(elapsed / 60))
            title_text = f"Sudah ~{mins} menit di {app_name}"
            sub_text = "Kalau sudah selesai balas pesan, langsung balik sebelum kebablasan."
        else:
            title_text = f"Autopilot terdeteksi: {app_name}"
            sub_text = "Tangan refleks Alt+Tab? Kamu sedang di tengah sesi fokus."

        h_lbl = Gtk.Label(label=title_text, xalign=0)
        h_lbl.get_style_context().add_class("overlay-heading")
        shell.pack_start(h_lbl, False, False, 0)

        s_lbl = Gtk.Label(label=sub_text, xalign=0)
        s_lbl.get_style_context().add_class("overlay-sub")
        s_lbl.set_line_wrap(True)
        shell.pack_start(s_lbl, False, False, 0)

        # Active task anchor box
        task_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        task_box.get_style_context().add_class("overlay-task-box")
        shell.pack_start(task_box, False, False, 0)

        t_lbl = Gtk.Label(
            label=f"Task #1: {active.title}" if active else "Belum ada task aktif",
            xalign=0,
        )
        t_lbl.get_style_context().add_class("hud-title")
        t_lbl.set_line_wrap(True)
        task_box.pack_start(t_lbl, False, False, 0)

        if active and active.next_step:
            ns_lbl = Gtk.Label(label=f"→ {active.next_step}", xalign=0)
            ns_lbl.get_style_context().add_class("hud-step")
            ns_lbl.set_line_wrap(True)
            task_box.pack_start(ns_lbl, False, False, 0)

        # Buttons
        btn_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        shell.pack_end(btn_row, False, False, 0)

        btn_back = self._make_btn("↩ Balik Kerja", "fa-btn-primary", self._return_to_work_window)
        btn_row.pack_start(btn_back, True, True, 0)

        def on_snooze(*_):
            self.guard.snooze(time.monotonic(), 120)
            win.destroy()
            self._flash_banner("Izin tambahan +2 menit", 3.0)

        btn_snooze = self._make_btn("+2 Menit", "fa-btn", on_snooze)
        btn_row.pack_start(btn_snooze, False, False, 0)

        def on_capture_from_chat(*_):
            self.guard.snooze(time.monotonic(), 120)
            win.destroy()
            self.open_capture_dialog(False)

        btn_cap = self._make_btn("+ Catat jadi Task", "fa-btn-warn", on_capture_from_chat)
        btn_row.pack_start(btn_cap, False, False, 0)

        self.overlay_win = win
        win.show_all()
        win.present()

    # =========================================================================
    # Timebox Finished Dialog (Anti-Nyangkut)
    # =========================================================================

    def open_timebox_dialog(self) -> None:
        if self.timebox_win:
            self.timebox_win.present()
            return

        active = self.store.get_active_task()
        if active is None:
            return

        win = Gtk.Window(title="Blok Waktu Selesai")
        win.set_position(Gtk.WindowPosition.CENTER)
        win.set_keep_above(True)
        win.set_default_size(480, 220)
        win.set_resizable(False)
        win.connect("destroy", lambda *_: setattr(self, "timebox_win", None))

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        box.set_border_width(20)
        win.add(box)

        h = Gtk.Label(label=f"⏱ Blok selesai: {active.title}", xalign=0)
        h.get_style_context().add_class("section-title")
        h.set_line_wrap(True)
        box.pack_start(h, False, False, 0)

        entry = Gtk.Entry()
        entry.set_text(active.next_step)
        entry.set_placeholder_text("Terakhir sampai mana / langkah berikutnya (1 baris)…")
        box.pack_start(entry, False, False, 0)

        btn_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        box.pack_end(btn_row, False, False, 0)

        def on_done(*_):
            win.destroy()
            self._complete_active_task()

        def on_extend(*_):
            if entry.get_text().strip():
                self.store.update_task(active.id, next_step=entry.get_text().strip())
            self.timebox_remaining = 15 * 60
            self.focus_running = True
            self._last_tick_ts = time.monotonic()
            win.destroy()
            self.refresh_hud()

        def on_rotate(*_):
            nxt = self.store.rotate_active_down(breadcrumb=entry.get_text())
            self.timebox_remaining = self.store.get_int_setting("timebox_minutes", 25) * 60
            self.focus_running = True
            self._last_tick_ts = time.monotonic()
            win.destroy()
            if nxt:
                self._flash_banner(f"Geser ke #1: {nxt.title}", 4.0)
            self.refresh_hud()
            self._refresh_queue_if_open()

        btn_row.pack_start(self._make_btn("✓ Selesai (Done)", "fa-btn-done", on_done), True, True, 0)
        btn_row.pack_start(self._make_btn("Lanjut +15m", "fa-btn-primary", on_extend), True, True, 0)
        btn_row.pack_start(self._make_btn("Geser ke #2", "fa-btn", on_rotate), True, True, 0)

        self.timebox_win = win
        win.show_all()
        win.present()

    # =========================================================================
    # Queue & Settings Drawer (Hari Ini / Inbox / Pengaturan)
    # =========================================================================

    def open_queue_window(self) -> None:
        if self.queue_win:
            self._populate_queue_lists()
            self.queue_win.present()
            return

        win = Gtk.Window(title="Focus Anchor — Antrean")
        win.set_default_size(640, 560)
        win.set_position(Gtk.WindowPosition.CENTER)
        win.connect("destroy", lambda *_: setattr(self, "queue_win", None))

        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        outer.set_border_width(20)
        win.add(outer)

        # Quick-add bar at top
        add_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        outer.pack_start(add_row, False, False, 0)

        self.q_entry = Gtk.Entry()
        self.q_entry.set_placeholder_text("Tambah task baru ke Hari Ini… (Enter)")
        add_row.pack_start(self.q_entry, True, True, 0)

        self.q_kind_combo = Gtk.ComboBoxText()
        self.q_kind_combo.append("support", "Support")
        self.q_kind_combo.append("major", "Major")
        self.q_kind_combo.set_active_id("support")
        add_row.pack_start(self.q_kind_combo, False, False, 0)

        def on_quick_add(*_):
            txt = self.q_entry.get_text().strip()
            if not txt:
                return
            kind = self.q_kind_combo.get_active_id() or "support"
            self.store.add_task(title=txt, kind=kind, bucket="today")
            self.q_entry.set_text("")
            self._populate_queue_lists()
            self.refresh_hud()

        self.q_entry.connect("activate", on_quick_add)
        add_row.pack_start(self._make_btn("+ Tambah", "fa-btn-primary", on_quick_add), False, False, 0)

        # Notebook tabs
        notebook = Gtk.Notebook()
        outer.pack_start(notebook, True, True, 0)

        # Tab 1: Hari Ini
        today_page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        today_page.set_border_width(12)

        today_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        today_page.pack_start(today_bar, False, False, 0)

        self.today_summary_lbl = Gtk.Label(xalign=0)
        self.today_summary_lbl.get_style_context().add_class("muted-text")
        today_bar.pack_start(self.today_summary_lbl, True, True, 0)

        def on_sort_quick(*_):
            self.store.sort_quick_wins_first()
            self._populate_queue_lists()
            self.refresh_hud()

        today_bar.pack_end(
            self._make_btn("Urutkan Cepat (Support dulu)", "fa-btn", on_sort_quick),
            False,
            False,
            0,
        )

        sc1 = Gtk.ScrolledWindow()
        sc1.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        self.today_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        sc1.add(self.today_box)
        today_page.pack_start(sc1, True, True, 0)
        notebook.append_page(today_page, Gtk.Label(label="Hari Ini"))

        # Tab 2: Inbox
        inbox_page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        inbox_page.set_border_width(12)
        sc2 = Gtk.ScrolledWindow()
        sc2.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        self.inbox_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        sc2.add(self.inbox_box)
        inbox_page.pack_start(sc2, True, True, 0)
        notebook.append_page(inbox_page, Gtk.Label(label="Inbox"))

        # Tab 3: Selesai (Catatan Mingguan)
        done_page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        done_page.set_border_width(12)

        done_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        done_page.pack_start(done_bar, False, False, 0)

        self.done_scope_combo = Gtk.ComboBoxText()
        self.done_scope_combo.append("week", "Minggu Ini")
        self.done_scope_combo.append("today", "Hari Ini")
        self.done_scope_combo.append("all", "Semua")
        self.done_scope_combo.set_active_id("week")
        self.done_scope_combo.connect("changed", lambda *_: self._populate_done_list())
        done_bar.pack_start(self.done_scope_combo, False, False, 0)

        self.done_summary_lbl = Gtk.Label(xalign=0)
        self.done_summary_lbl.get_style_context().add_class("muted-text")
        done_bar.pack_start(self.done_summary_lbl, True, True, 0)

        done_bar.pack_end(
            self._make_btn("Ekspor .md", "fa-btn", self._export_done_markdown),
            False,
            False,
            0,
        )
        done_bar.pack_end(
            self._make_btn("Salin Markdown", "fa-btn-primary", self._copy_done_markdown),
            False,
            False,
            0,
        )

        self.done_status_lbl = Gtk.Label(xalign=0)
        self.done_status_lbl.get_style_context().add_class("hud-status-banner")
        done_page.pack_start(self.done_status_lbl, False, False, 0)

        sc3 = Gtk.ScrolledWindow()
        sc3.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        self.done_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        sc3.add(self.done_box)
        done_page.pack_start(sc3, True, True, 0)
        notebook.append_page(done_page, Gtk.Label(label="Selesai"))

        # Tab 4: Pengaturan
        notebook.append_page(self._build_settings_tab(), Gtk.Label(label="Pengaturan"))

        self.queue_win = win
        self._populate_queue_lists()
        win.show_all()
        win.present()

    def _refresh_queue_if_open(self) -> None:
        if self.queue_win:
            self._populate_queue_lists()

    def _clear_box(self, box: Gtk.Box) -> None:
        for child in box.get_children():
            box.remove(child)

    def _populate_queue_lists(self) -> None:
        if not self.queue_win:
            return
        self._clear_box(self.today_box)
        self._clear_box(self.inbox_box)

        today_tasks = self.store.list_tasks("today")
        done_today = len(self.store.list_tasks("done"))
        max_active = self.store.get_int_setting("max_active_today", 3)
        active_cnt = min(len(today_tasks), max_active)
        waiting_cnt = max(0, len(today_tasks) - max_active)
        if waiting_cnt > 0:
            self.today_summary_lbl.set_text(
                f"{active_cnt}/{max_active} aktif · {waiting_cnt} menunggu · {done_today} selesai"
            )
        else:
            self.today_summary_lbl.set_text(
                f"{active_cnt}/{max_active} aktif · {done_today} selesai"
            )

        if not today_tasks:
            empty = Gtk.Label(label="Antrean Hari Ini kosong. Tambah task di atas atau tarik dari Inbox.")
            empty.get_style_context().add_class("muted-text")
            empty.set_margin_top(24)
            self.today_box.pack_start(empty, False, False, 0)
        else:
            for idx, task in enumerate(today_tasks):
                if idx == max_active:
                    div = Gtk.Label(
                        label=f"── Menunggu giliran (slot aktif penuh {max_active}/{max_active}) ──",
                        xalign=0,
                    )
                    div.get_style_context().add_class("waiting-divider")
                    self.today_box.pack_start(div, False, False, 0)
                self.today_box.pack_start(
                    self._build_task_card(
                        task,
                        rank=idx + 1,
                        is_today=True,
                        total=len(today_tasks),
                        is_waiting=(idx >= max_active),
                    ),
                    False,
                    False,
                    0,
                )

        inbox_tasks = self.store.list_tasks("inbox")
        if not inbox_tasks:
            empty_in = Gtk.Label(label="Inbox kosong. Semua ide/task nanti bisa ditampung di sini.")
            empty_in.get_style_context().add_class("muted-text")
            empty_in.set_margin_top(24)
            self.inbox_box.pack_start(empty_in, False, False, 0)
        else:
            for task in inbox_tasks:
                self.inbox_box.pack_start(
                    self._build_task_card(task, rank=None, is_today=False, total=len(inbox_tasks)),
                    False,
                    False,
                    0,
                )

        self.today_box.show_all()
        self.inbox_box.show_all()
        self._populate_done_list()

    def _populate_done_list(self) -> None:
        if not self.queue_win or not hasattr(self, "done_box"):
            return
        self._clear_box(self.done_box)
        scope = self.done_scope_combo.get_active_id() or "week"
        if scope == "today":
            since = self.store.start_of_today()
        elif scope == "all":
            since = None
        else:
            since = self.store.start_of_week()

        done_tasks = self.store.list_completed_since(since)
        self.done_summary_lbl.set_text(f"{len(done_tasks)} task selesai")

        if not done_tasks:
            empty = Gtk.Label(label="Belum ada task selesai pada periode ini.")
            empty.get_style_context().add_class("muted-text")
            empty.set_margin_top(24)
            self.done_box.pack_start(empty, False, False, 0)
            self.done_box.show_all()
            return

        grouped: dict[str, list[Task]] = {}
        for t in done_tasks:
            day_key = (t.completed_at or "")[:10] or "Tanpa tanggal"
            grouped.setdefault(day_key, []).append(t)

        for day_key, items in grouped.items():
            hdr = Gtk.Label(label=f"{day_key}  ({len(items)} selesai)", xalign=0)
            hdr.get_style_context().add_class("section-title")
            hdr.set_margin_top(6)
            self.done_box.pack_start(hdr, False, False, 0)

            for task in items:
                card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
                card.get_style_context().add_class("card-row")

                top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
                card.pack_start(top, False, False, 0)

                hhmm = (task.completed_at or "")[11:16]
                time_txt = f"  [{hhmm}]" if hhmm else ""
                title_lbl = Gtk.Label(label=f"✓ {task.title}{time_txt}", xalign=0)
                title_lbl.get_style_context().add_class("hud-title")
                title_lbl.set_line_wrap(True)
                top.pack_start(title_lbl, True, True, 0)

                badge = Gtk.Label(label="Major" if task.kind == "major" else "Support")
                badge.get_style_context().add_class(
                    "badge-major" if task.kind == "major" else "badge-support"
                )
                top.pack_end(badge, False, False, 0)

                if task.description:
                    desc_lbl = Gtk.Label(label=task.description, xalign=0)
                    desc_lbl.get_style_context().add_class("task-desc")
                    desc_lbl.set_line_wrap(True)
                    card.pack_start(desc_lbl, False, False, 0)

                if task.next_step:
                    note_lbl = Gtk.Label(label=f"Catatan: {task.next_step}", xalign=0)
                    note_lbl.get_style_context().add_class("hud-step")
                    note_lbl.set_line_wrap(True)
                    card.pack_start(note_lbl, False, False, 0)

                if task.done_problem or task.done_solution or task.done_action:
                    notes_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
                    notes_box.get_style_context().add_class("done-notes-box")
                    for label_name, val in (
                        ("Permasalahan", task.done_problem),
                        ("Solusi", task.done_solution),
                        ("Action", task.done_action),
                    ):
                        if val:
                            n_lbl = Gtk.Label(label=f"{label_name}: {val}", xalign=0)
                            n_lbl.get_style_context().add_class("task-desc")
                            n_lbl.set_line_wrap(True)
                            notes_box.pack_start(n_lbl, False, False, 0)
                    card.pack_start(notes_box, False, False, 0)

                done_links = self._build_linked_threads_box(task.id, allow_unlink=True)
                if done_links is not None:
                    card.pack_start(done_links, False, False, 0)

                done_subs = self._build_subtasks_box(task.id, editable=True)
                if done_subs is not None:
                    card.pack_start(done_subs, False, False, 0)

                act = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
                card.pack_start(act, False, False, 0)
                has_notes = bool(task.done_problem or task.done_solution or task.done_action)
                act.pack_start(
                    self._make_btn(
                        "Edit Catatan" if has_notes else "+ Catatan",
                        "fa-btn-primary" if not has_notes else "fa-btn",
                        lambda *_, t=task: self.open_done_notes_dialog(t, False),
                    ),
                    False,
                    False,
                    0,
                )
                act.pack_start(
                    self._make_btn(
                        "+ Thread",
                        "fa-btn",
                        lambda *_, t=task: self.open_link_thread_dialog(t),
                    ),
                    False,
                    False,
                    0,
                )
                act.pack_start(
                    self._make_btn(
                        "+ Subtask",
                        "fa-btn",
                        lambda *_, t=task: self.open_add_subtask_dialog(t),
                    ),
                    False,
                    False,
                    0,
                )
                act.pack_start(
                    self._make_btn(
                        "Edit",
                        "fa-btn",
                        lambda *_, t=task: self.open_edit_task_dialog(t),
                    ),
                    False,
                    False,
                    0,
                )
                act.pack_start(
                    self._make_btn(
                        "↩ Hari Ini",
                        "fa-btn-ghost",
                        lambda *_, tid=task.id: self._send_to_bucket(tid, "today"),
                    ),
                    False,
                    False,
                    0,
                )
                act.pack_end(
                    self._make_btn(
                        "Hapus",
                        "fa-btn-ghost",
                        lambda *_, tid=task.id: self._delete_from_list(tid),
                    ),
                    False,
                    False,
                    0,
                )
                self.done_box.pack_start(card, False, False, 0)

        self.done_box.show_all()

    def _copy_done_markdown(self, *_) -> None:
        scope = self.done_scope_combo.get_active_id() or "week"
        md = self.store.format_completed_markdown(scope=scope)
        clip = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
        clip.set_text(md, -1)
        clip.store()
        self.done_status_lbl.set_text("✓ Ringkasan Markdown disalin ke clipboard.")

    def _export_done_markdown(self, *_) -> None:
        scope = self.done_scope_combo.get_active_id() or "week"
        md = self.store.format_completed_markdown(scope=scope)
        reports_dir = self.store.db_path.parent / "reports"
        reports_dir.mkdir(parents=True, exist_ok=True)
        now = datetime.now()
        iso_year, iso_week, _ = now.isocalendar()
        if scope == "today":
            fname = f"hari-ini-{now.strftime('%Y-%m-%d')}.md"
        elif scope == "all":
            fname = f"semua-{now.strftime('%Y-%m-%d')}.md"
        else:
            fname = f"minggu-{iso_year}-W{iso_week:02d}.md"
        out_path = reports_dir / fname
        out_path.write_text(md, encoding="utf-8")
        self.done_status_lbl.set_text(f"✓ Tersimpan di {out_path}")

    def _build_task_card(
        self,
        task: Task,
        rank: Optional[int],
        is_today: bool,
        total: int,
        is_waiting: bool = False,
    ) -> Gtk.Box:
        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        card.get_style_context().add_class("card-row")
        if is_today and rank == 1:
            card.get_style_context().add_class("active-row")
        elif is_today and is_waiting:
            card.get_style_context().add_class("waiting-row")

        top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        card.pack_start(top, False, False, 0)

        prefix = f"#{rank}  " if rank is not None else ""
        title_lbl = Gtk.Label(label=f"{prefix}{task.title}", xalign=0)
        title_lbl.get_style_context().add_class("hud-title")
        title_lbl.set_line_wrap(True)
        top.pack_start(title_lbl, True, True, 0)

        badge = Gtk.Label(label="Major" if task.kind == "major" else "Support")
        badge.get_style_context().add_class(
            "badge-major" if task.kind == "major" else "badge-support"
        )
        top.pack_end(badge, False, False, 0)

        if task.due_time:
            due_lbl = Gtk.Label(label=f"⏰ {task.due_time}")
            due_lbl.get_style_context().add_class("badge-due")
            top.pack_end(due_lbl, False, False, 0)

        if task.description:
            desc_lbl = Gtk.Label(label=task.description, xalign=0)
            desc_lbl.get_style_context().add_class("task-desc")
            desc_lbl.set_line_wrap(True)
            card.pack_start(desc_lbl, False, False, 0)

        if task.next_step:
            step_lbl = Gtk.Label(label=f"→ {task.next_step}", xalign=0)
            step_lbl.get_style_context().add_class("hud-step")
            step_lbl.set_line_wrap(True)
            card.pack_start(step_lbl, False, False, 0)

        links_widget = self._build_linked_threads_box(task.id, allow_unlink=True)
        if links_widget is not None:
            card.pack_start(links_widget, False, False, 0)

        subtasks_widget = self._build_subtasks_box(task.id, editable=True)
        if subtasks_widget is not None:
            card.pack_start(subtasks_widget, False, False, 0)

        actions = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        card.pack_start(actions, False, False, 0)

        if is_today:
            if rank and rank > 1:
                actions.pack_start(
                    self._make_btn("↑", "fa-btn", lambda *_, tid=task.id: self._move_task(tid, -1)),
                    False,
                    False,
                    0,
                )
                actions.pack_start(
                    self._make_btn(
                        "Jadikan #1", "fa-btn-primary", lambda *_, tid=task.id: self._promote_task(tid)
                    ),
                    False,
                    False,
                    0,
                )
            if rank and rank < total:
                actions.pack_start(
                    self._make_btn("↓", "fa-btn", lambda *_, tid=task.id: self._move_task(tid, 1)),
                    False,
                    False,
                    0,
                )
            actions.pack_start(
                self._make_btn("✓ Done", "fa-btn-done", lambda *_, tid=task.id: self._done_from_list(tid)),
                False,
                False,
                0,
            )
            actions.pack_start(
                self._make_btn(
                    "+ Thread",
                    "fa-btn",
                    lambda *_, t=task: self.open_link_thread_dialog(t),
                ),
                False,
                False,
                0,
            )
            actions.pack_start(
                self._make_btn(
                    "+ Subtask",
                    "fa-btn",
                    lambda *_, t=task: self.open_add_subtask_dialog(t),
                ),
                False,
                False,
                0,
            )
            actions.pack_end(
                self._make_btn(
                    "→ Inbox", "fa-btn-ghost", lambda *_, tid=task.id: self._send_to_bucket(tid, "inbox")
                ),
                False,
                False,
                0,
            )
        else:
            actions.pack_start(
                self._make_btn(
                    "→ Hari Ini",
                    "fa-btn-primary",
                    lambda *_, tid=task.id: self._send_to_bucket(tid, "today"),
                ),
                False,
                False,
                0,
            )
            actions.pack_start(
                self._make_btn(
                    "+ Thread",
                    "fa-btn",
                    lambda *_, t=task: self.open_link_thread_dialog(t),
                ),
                False,
                False,
                0,
            )
            actions.pack_start(
                self._make_btn(
                    "+ Subtask",
                    "fa-btn",
                    lambda *_, t=task: self.open_add_subtask_dialog(t),
                ),
                False,
                False,
                0,
            )

        actions.pack_end(
            self._make_btn("Hapus", "fa-btn-ghost", lambda *_, tid=task.id: self._delete_from_list(tid)),
            False,
            False,
            0,
        )
        actions.pack_end(
            self._make_btn("Edit", "fa-btn-ghost", lambda *_, t=task: self.open_edit_task_dialog(t)),
            False,
            False,
            0,
        )
        return card

    def _move_task(self, task_id: int, direction: int) -> None:
        self.store.move_position(task_id, direction)
        self._populate_queue_lists()
        self.refresh_hud()

    def _promote_task(self, task_id: int) -> None:
        self.store.bring_to_top(task_id)
        self._populate_queue_lists()
        self.refresh_hud()

    def _done_from_list(self, task_id: int) -> None:
        done_task, _ = self.store.complete_task(task_id)
        self._populate_queue_lists()
        self.refresh_hud()
        if done_task is not None:
            GLib.idle_add(self.open_done_notes_dialog, done_task, True)

    def open_done_notes_dialog(self, task: Task, is_just_completed: bool = False) -> bool:
        fresh = self.store.get_task(task.id) or task
        dlg = Gtk.Dialog(
            title="Catatan Selesai (Opsional)",
            transient_for=self.queue_win or self.hud_win,
            flags=Gtk.DialogFlags.MODAL,
        )
        dlg.set_default_size(520, 410)
        dlg.set_position(Gtk.WindowPosition.CENTER)
        dlg.set_keep_above(True)

        box = dlg.get_content_area()
        box.set_border_width(18)
        box.set_spacing(10)

        hdr_txt = (
            f"✓ Selesai: {fresh.title}"
            if is_just_completed
            else f"Catatan Selesai: {fresh.title}"
        )
        hdr = Gtk.Label(label=hdr_txt, xalign=0)
        hdr.get_style_context().add_class("section-title")
        hdr.set_line_wrap(True)
        box.pack_start(hdr, False, False, 0)

        sub = Gtk.Label(
            label="Semua kolom opsional — klik Lewati (atau Esc) jika mau diisi nanti di tab Selesai.",
            xalign=0,
        )
        sub.get_style_context().add_class("muted-text")
        sub.set_line_wrap(True)
        box.pack_start(sub, False, False, 0)

        def make_text_field(label_text: str, initial: str) -> Gtk.TextView:
            lbl = Gtk.Label(label=label_text, xalign=0)
            lbl.get_style_context().add_class("muted-text")
            box.pack_start(lbl, False, False, 0)

            sc = Gtk.ScrolledWindow()
            sc.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
            sc.set_min_content_height(62)
            sc.get_style_context().add_class("desc-frame")
            tv = Gtk.TextView()
            tv.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
            tv.get_buffer().set_text(initial)
            sc.add(tv)
            box.pack_start(sc, True, True, 0)
            return tv

        tv_problem = make_text_field("Permasalahan (apa yang terjadi / akar masalah):", fresh.done_problem)
        tv_solution = make_text_field("Solusi yang didapat:", fresh.done_solution)
        tv_action = make_text_field("Action yang dilakukan:", fresh.done_action)

        dlg.add_button("Lewati" if is_just_completed else "Batal", Gtk.ResponseType.CANCEL)
        save_btn = dlg.add_button("Simpan Catatan", Gtk.ResponseType.OK)
        save_btn.get_style_context().add_class("fa-btn-primary")
        dlg.set_default_response(Gtk.ResponseType.OK)

        def read_tv(tv: Gtk.TextView) -> str:
            buf = tv.get_buffer()
            return buf.get_text(buf.get_start_iter(), buf.get_end_iter(), True).strip()

        dlg.show_all()
        if dlg.run() == Gtk.ResponseType.OK:
            self.store.update_done_notes(
                fresh.id,
                problem=read_tv(tv_problem),
                solution=read_tv(tv_solution),
                action=read_tv(tv_action),
            )
            self._refresh_queue_if_open()
            self._flash_banner("✓ Catatan selesai tersimpan", 3.0)
        dlg.destroy()
        return False

    def _send_to_bucket(self, task_id: int, bucket: str) -> None:
        self.store.move_bucket(task_id, bucket)
        self._populate_queue_lists()
        self.refresh_hud()

    def _delete_from_list(self, task_id: int) -> None:
        self.store.delete_task(task_id)
        self._populate_queue_lists()
        self.refresh_hud()

    def open_edit_task_dialog(self, task: Task) -> None:
        dlg = Gtk.Dialog(
            title="Edit Task",
            transient_for=self.queue_win or self.hud_win,
            flags=Gtk.DialogFlags.MODAL,
        )
        dlg.set_default_size(500, 360)
        box = dlg.get_content_area()
        box.set_border_width(18)
        box.set_spacing(10)

        t_lbl = Gtk.Label(label="Judul singkat:", xalign=0)
        t_lbl.get_style_context().add_class("muted-text")
        box.pack_start(t_lbl, False, False, 0)

        title_entry = Gtk.Entry()
        title_entry.set_text(task.title)
        box.pack_start(title_entry, False, False, 0)

        d_lbl = Gtk.Label(label="Deskripsi:", xalign=0)
        d_lbl.get_style_context().add_class("muted-text")
        box.pack_start(d_lbl, False, False, 0)

        desc_sc = Gtk.ScrolledWindow()
        desc_sc.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        desc_sc.set_min_content_height(96)
        desc_sc.get_style_context().add_class("desc-frame")
        desc_view = Gtk.TextView()
        desc_view.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
        desc_view.get_buffer().set_text(task.description)
        desc_sc.add(desc_view)
        box.pack_start(desc_sc, True, True, 0)

        meta_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        box.pack_start(meta_row, False, False, 0)

        rb_support = Gtk.RadioButton.new_with_label(None, "Support")
        rb_major = Gtk.RadioButton.new_with_label_from_widget(rb_support, "Major")
        if task.kind == "major":
            rb_major.set_active(True)
        else:
            rb_support.set_active(True)
        meta_row.pack_start(rb_support, False, False, 0)
        meta_row.pack_start(rb_major, False, False, 0)

        due_entry = Gtk.Entry()
        due_entry.set_text(task.due_time)
        due_entry.set_placeholder_text("Jam (opsional, mis 14:00)")
        due_entry.set_width_chars(18)
        meta_row.pack_end(due_entry, False, False, 0)

        step_entry = Gtk.Entry()
        step_entry.set_text(task.next_step)
        step_entry.set_placeholder_text("Langkah berikutnya (opsional)…")
        box.pack_start(step_entry, False, False, 0)

        dlg.add_button("Batal", Gtk.ResponseType.CANCEL)
        save_btn = dlg.add_button("Simpan", Gtk.ResponseType.OK)
        save_btn.get_style_context().add_class("fa-btn-primary")
        dlg.set_default_response(Gtk.ResponseType.OK)

        dlg.show_all()
        if dlg.run() == Gtk.ResponseType.OK:
            buf = desc_view.get_buffer()
            desc_txt = buf.get_text(buf.get_start_iter(), buf.get_end_iter(), True)
            self.store.update_task(
                task.id,
                title=title_entry.get_text(),
                description=desc_txt,
                kind="major" if rb_major.get_active() else "support",
                due_time=due_entry.get_text(),
                next_step=step_entry.get_text(),
            )
            self._populate_queue_lists()
            self.refresh_hud()
        dlg.destroy()

    def _build_subtasks_box(self, task_id: int, editable: bool = True) -> Optional[Gtk.Box]:
        subs = self.store.list_subtasks(task_id)
        if not subs:
            return None
        container = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        for st in subs:
            row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
            row.get_style_context().add_class("subtask-row")

            if editable:
                chk = Gtk.CheckButton(label=st.title)
                chk.set_active(st.is_done)
                if st.is_done:
                    chk.get_style_context().add_class("subtask-done")

                def on_toggle(_btn, sid=st.id):
                    self.store.toggle_subtask(sid)
                    self._populate_queue_lists()
                    self.refresh_hud()

                chk.connect("toggled", on_toggle)
                row.pack_start(chk, True, True, 0)

                rm_btn = Gtk.Button(label="×")
                rm_btn.set_relief(Gtk.ReliefStyle.NONE)
                rm_btn.get_style_context().add_class("pet-card-dismiss")
                rm_btn.set_tooltip_text("Hapus subtask")

                def on_del(*_, sid=st.id):
                    self.store.delete_subtask(sid)
                    self._populate_queue_lists()
                    self.refresh_hud()

                rm_btn.connect("clicked", on_del)
                row.pack_end(rm_btn, False, False, 0)
            else:
                mark = "☑" if st.is_done else "☐"
                lbl = Gtk.Label(label=f"{mark} {st.title}", xalign=0)
                if st.is_done:
                    lbl.get_style_context().add_class("subtask-done")
                lbl.set_line_wrap(True)
                row.pack_start(lbl, True, True, 0)

            container.pack_start(row, False, False, 0)
        return container

    def open_add_subtask_dialog(self, task: Task) -> None:
        dlg = Gtk.Dialog(
            title=f"Subtask — {task.title[:36]}",
            transient_for=self.queue_win or self.hud_win,
            flags=Gtk.DialogFlags.MODAL,
        )
        dlg.set_default_size(460, 260)
        box = dlg.get_content_area()
        box.set_border_width(18)
        box.set_spacing(12)

        hdr = Gtk.Label(label=f"Subtask untuk: {task.title}", xalign=0)
        hdr.get_style_context().add_class("section-title")
        hdr.set_line_wrap(True)
        box.pack_start(hdr, False, False, 0)

        input_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        box.pack_start(input_row, False, False, 0)

        entry = Gtk.Entry()
        entry.set_placeholder_text("Tulis subtask tambahan… (Enter = tambah)")
        input_row.pack_start(entry, True, True, 0)

        sc = Gtk.ScrolledWindow()
        sc.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        list_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        sc.add(list_box)
        box.pack_start(sc, True, True, 0)

        def rebuild_list() -> None:
            for ch in list_box.get_children():
                list_box.remove(ch)
            subs_box = self._build_subtasks_box(task.id, editable=True)
            if subs_box is None:
                empty = Gtk.Label(label="Belum ada subtask. Ketik di atas lalu tekan Enter.", xalign=0)
                empty.get_style_context().add_class("muted-text")
                list_box.pack_start(empty, False, False, 0)
            else:
                list_box.pack_start(subs_box, False, False, 0)
            list_box.show_all()

        def on_add(*_):
            txt = entry.get_text().strip()
            if not txt:
                return
            self.store.add_subtask(task.id, txt)
            entry.set_text("")
            rebuild_list()
            self._populate_queue_lists()
            self.refresh_hud()
            entry.grab_focus()

        entry.connect("activate", on_add)
        input_row.pack_start(self._make_btn("+ Tambah", "fa-btn-primary", on_add), False, False, 0)

        rebuild_list()
        dlg.add_button("Selesai", Gtk.ResponseType.CLOSE)
        dlg.show_all()
        entry.grab_focus()
        dlg.run()
        dlg.destroy()

    def _build_linked_threads_box(
        self, task_id: int, allow_unlink: bool = True
    ) -> Optional[Gtk.Box]:
        links = self.store.list_task_threads(task_id)
        if not links:
            return None
        container = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        for lk in links:
            chip = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
            chip.get_style_context().add_class("thread-chip")

            open_btn = Gtk.Button(label=f"🔗 {lk.thread_title[:44]}")
            open_btn.set_relief(Gtk.ReliefStyle.NONE)
            open_btn.get_style_context().add_class("thread-chip-open")
            open_btn.set_halign(Gtk.Align.START)
            open_btn.set_tooltip_text(f"Buka {lk.thread_id} di GetBB")
            open_btn.connect("clicked", lambda *_, tid=lk.thread_id: self._focus_bb_window(tid))
            chip.pack_start(open_btn, True, True, 0)

            if allow_unlink:
                rm_btn = Gtk.Button(label="×")
                rm_btn.set_relief(Gtk.ReliefStyle.NONE)
                rm_btn.get_style_context().add_class("pet-card-dismiss")
                rm_btn.set_tooltip_text("Lepas thread dari task ini")

                def on_unlink(*_, tid=lk.thread_id, t_id=task_id):
                    self.store.unlink_thread(t_id, tid)
                    self._populate_queue_lists()
                    self.refresh_hud()

                rm_btn.connect("clicked", on_unlink)
                chip.pack_end(rm_btn, False, False, 0)

            container.pack_start(chip, False, False, 0)
        return container

    def open_link_thread_dialog(self, task: Task) -> None:
        dlg = Gtk.Dialog(
            title=f"Hubungkan Thread BB — {task.title[:36]}",
            transient_for=self.queue_win or self.hud_win,
            flags=Gtk.DialogFlags.MODAL,
        )
        dlg.set_default_size(520, 440)
        box = dlg.get_content_area()
        box.set_border_width(18)
        box.set_spacing(12)

        hdr = Gtk.Label(
            label=f"Tempel thread BB ke task: {task.title}",
            xalign=0,
        )
        hdr.get_style_context().add_class("section-title")
        hdr.set_line_wrap(True)
        box.pack_start(hdr, False, False, 0)

        # Manual paste row (supports thr_..., @thread:thr_..., or full URL)
        paste_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        box.pack_start(paste_row, False, False, 0)

        ref_entry = Gtk.Entry()
        ref_entry.set_placeholder_text("Paste @thread:thr_... / ID / URL thread BB…")
        paste_row.pack_start(ref_entry, True, True, 0)

        status_lbl = Gtk.Label(xalign=0)
        status_lbl.get_style_context().add_class("hud-status-banner")

        def refresh_after_link() -> None:
            self._populate_queue_lists()
            self.refresh_hud()

        def on_paste_add(*_):
            raw = ref_entry.get_text().strip()
            tid = extract_thread_id(raw)
            if not tid:
                status_lbl.set_text("Format tidak dikenali (contoh: thr_abc123 atau @thread:thr_abc123).")
                return
            # Resolve title if present in recent snapshot
            known = {t.id: t.title for t in self._bb_snapshot.recent_threads}
            for t in self._bb_snapshot.active:
                known[t.id] = t.title
            self.store.link_thread(task.id, tid, known.get(tid, tid))
            ref_entry.set_text("")
            status_lbl.set_text(f"✓ Thread {tid} terhubung.")
            refresh_after_link()
            populate_recent()

        ref_entry.connect("activate", on_paste_add)
        paste_row.pack_start(
            self._make_btn("+ Tempel", "fa-btn-primary", on_paste_add), False, False, 0
        )
        box.pack_start(status_lbl, False, False, 0)

        sub = Gtk.Label(label="Atau pilih dari thread BB terbaru (1 klik):", xalign=0)
        sub.get_style_context().add_class("muted-text")
        box.pack_start(sub, False, False, 0)

        sc = Gtk.ScrolledWindow()
        sc.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        list_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        sc.add(list_box)
        box.pack_start(sc, True, True, 0)

        def populate_recent() -> None:
            for ch in list_box.get_children():
                list_box.remove(ch)
            linked_ids = {lk.thread_id for lk in self.store.list_task_threads(task.id)}
            # Merge active + recentThreads without duplicates
            seen: set[str] = set()
            candidates = []
            for t in (*self._bb_snapshot.active, *self._bb_snapshot.recent_threads):
                if t.id not in seen:
                    seen.add(t.id)
                    candidates.append(t)

            if not candidates:
                empty = Gtk.Label(
                    label="Daftar thread BB belum tersedia. Paste ID thread di kolom atas.",
                    xalign=0,
                )
                empty.get_style_context().add_class("muted-text")
                list_box.pack_start(empty, False, False, 0)
            else:
                for th in candidates:
                    row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
                    row.get_style_context().add_class("card-row")
                    icon = "⚙" if th.status == "active" else ("⚠" if th.status == "error" else "✓")
                    lbl = Gtk.Label(label=f"{icon} {th.title[:44]}", xalign=0)
                    lbl.set_ellipsize(Pango.EllipsizeMode.END)
                    row.pack_start(lbl, True, True, 0)

                    if th.id in linked_ids:
                        btn = self._make_btn(
                            "✓ Terhubung",
                            "fa-btn-ghost",
                            lambda *_, tid=th.id: (
                                self.store.unlink_thread(task.id, tid),
                                refresh_after_link(),
                                populate_recent(),
                            ),
                        )
                    else:
                        btn = self._make_btn(
                            "+ Pilih",
                            "fa-btn-primary",
                            lambda *_, tid=th.id, title=th.title: (
                                self.store.link_thread(task.id, tid, title),
                                status_lbl.set_text(f"✓ {title[:36]} terhubung."),
                                refresh_after_link(),
                                populate_recent(),
                            ),
                        )
                    row.pack_end(btn, False, False, 0)
                    list_box.pack_start(row, False, False, 0)
            list_box.show_all()

        populate_recent()
        dlg.add_button("Selesai", Gtk.ResponseType.CLOSE)
        dlg.show_all()
        dlg.run()
        dlg.destroy()

    def _build_settings_tab(self) -> Gtk.Box:
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        page.set_border_width(16)

        chk_guard = Gtk.CheckButton(label="Aktifkan Detour Guard (deteksi Discord/WA/YouTube)")
        chk_guard.set_active(self.store.get_bool_setting("guard_enabled"))
        page.pack_start(chk_guard, False, False, 0)

        chk_pet = Gtk.CheckButton(label="Aktifkan Companion Pet (dari ~/.codex/pets)")
        chk_pet.set_active(self.store.get_bool_setting("pet_enabled"))
        page.pack_start(chk_pet, False, False, 0)

        chk_bb = Gtk.CheckButton(label="Pantau thread BB berjalan & selesai (via bb CLI)")
        chk_bb.set_active(self.store.get_bool_setting("bb_monitor_enabled"))
        page.pack_start(chk_bb, False, False, 0)

        grid = Gtk.Grid(column_spacing=12, row_spacing=10)
        page.pack_start(grid, False, False, 0)

        def add_field(row: int, label: str, key: str) -> Gtk.Entry:
            lbl = Gtk.Label(label=label, xalign=0)
            ent = Gtk.Entry()
            ent.set_text(self.store.get_setting(key))
            ent.set_hexpand(True)
            grid.attach(lbl, 0, row, 1, 1)
            grid.attach(ent, 1, row, 1, 1)
            return ent

        e_timebox = add_field(0, "Durasi Timebox (menit):", "timebox_minutes")
        e_max_active = add_field(1, "Batas Konteks Aktif Hari Ini:", "max_active_today")
        e_chat_sec = add_field(2, "Batas Detour Chat (detik):", "chat_detour_seconds")
        e_ent_sec = add_field(3, "Batas Detour Hiburan (detik):", "entertainment_detour_seconds")
        e_chat_kw = add_field(4, "Kata kunci Chat (koma):", "chat_keywords")
        e_ent_kw = add_field(5, "Kata kunci Hiburan (koma):", "entertainment_keywords")

        pet_lbl = Gtk.Label(label="Karakter Pet:", xalign=0)
        pet_combo = Gtk.ComboBoxText()
        available_pets = discover_pets()
        for pkg in available_pets:
            pet_combo.append(pkg.id, pkg.display_name)
        pet_combo.set_active_id(self.store.get_setting("pet_id"))
        if pet_combo.get_active_id() is None and available_pets:
            pet_combo.set_active(0)
        grid.attach(pet_lbl, 0, 6, 1, 1)
        grid.attach(pet_combo, 1, 6, 1, 1)

        status_lbl = Gtk.Label(xalign=0)
        status_lbl.get_style_context().add_class("hud-status-banner")
        page.pack_start(status_lbl, False, False, 0)

        def save_settings(*_):
            self.store.set_setting("guard_enabled", "1" if chk_guard.get_active() else "0")
            self.store.set_setting("pet_enabled", "1" if chk_pet.get_active() else "0")
            self.store.set_setting("bb_monitor_enabled", "1" if chk_bb.get_active() else "0")
            self.store.set_setting("timebox_minutes", e_timebox.get_text().strip() or "25")
            self.store.set_setting("max_active_today", e_max_active.get_text().strip() or "3")
            self.store.set_setting("chat_detour_seconds", e_chat_sec.get_text().strip() or "120")
            self.store.set_setting(
                "entertainment_detour_seconds", e_ent_sec.get_text().strip() or "20"
            )
            self.store.set_setting("chat_keywords", e_chat_kw.get_text().strip())
            self.store.set_setting("entertainment_keywords", e_ent_kw.get_text().strip())

            chosen_pet = pet_combo.get_active_id()
            if chosen_pet:
                self.store.set_setting("pet_id", chosen_pet)
                if self.pet:
                    self.pet.load_pet(chosen_pet)

            if self.pet:
                if chk_pet.get_active():
                    self.pet.show()
                else:
                    self.pet.hide()

            self.bb_monitor.enabled = chk_bb.get_active()
            self.guard.update_config(self._load_guard_config())
            if not self.focus_running:
                self.timebox_remaining = self.store.get_int_setting("timebox_minutes", 25) * 60
            self._populate_queue_lists()
            self.refresh_hud()
            status_lbl.set_text("✓ Pengaturan tersimpan.")

        save_btn = self._make_btn("Simpan Pengaturan", "fa-btn-primary", save_settings)
        save_btn.set_halign(Gtk.Align.START)
        page.pack_start(save_btn, False, False, 0)
        return page

    # =========================================================================
    # Lifecycle
    # =========================================================================

    def _on_quit(self, *_) -> None:
        if hasattr(self, "bb_monitor"):
            self.bb_monitor.stop()
        if self.pet:
            self.pet.destroy()
        self.ipc.stop()
        self.store.close()
        Gtk.main_quit()

    def run(self) -> None:
        Gtk.main()

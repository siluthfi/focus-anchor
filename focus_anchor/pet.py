"""Desktop Companion Pet renderer using local Codex v2 spritesheets (~/.codex/pets)."""

from __future__ import annotations

import json
import os
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Optional

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk, Pango  # noqa: E402

# Codex atlas row map: v1 = 8x9 (1536x1872), v2 = 8x11 (1536x2288)
ATLAS_COLS = 8
ATLAS_ROWS_V1 = 9
ATLAS_ROWS_V2 = 11

STATE_TO_ROW: dict[str, int] = {
    "idle": 0,
    "running-right": 1,
    "running-left": 2,
    "waving": 3,
    "jumping": 4,
    "failed": 5,
    "waiting": 6,
    "running": 7,
    "review": 8,
}


@dataclass(frozen=True)
class PetPackage:
    id: str
    display_name: str
    description: str
    spritesheet_path: Path
    sprite_version: int = 2


def default_pets_dir() -> Path:
    codex_home = os.environ.get("CODEX_HOME")
    if codex_home:
        return Path(codex_home) / "pets"
    return Path.home() / ".codex" / "pets"


def discover_pets(pets_dir: Optional[Path] = None) -> list[PetPackage]:
    base = pets_dir or default_pets_dir()
    if not base.is_dir():
        return []
    found: list[PetPackage] = []
    for child in sorted(base.iterdir()):
        if not child.is_dir():
            continue
        manifest = child / "pet.json"
        if not manifest.is_file():
            continue
        try:
            meta = json.loads(manifest.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        sprite_rel = meta.get("spritesheetPath") or "spritesheet.webp"
        sprite_path = child / sprite_rel
        if not sprite_path.is_file():
            continue
        ver = int(meta.get("spriteVersionNumber") or 1)
        found.append(
            PetPackage(
                id=str(meta.get("id") or child.name),
                display_name=str(meta.get("displayName") or child.name),
                description=str(meta.get("description") or ""),
                spritesheet_path=sprite_path,
                sprite_version=ver,
            )
        )
    return found


def _pixbuf_has_visible_pixels(pb: GdkPixbuf.Pixbuf) -> bool:
    if not pb.get_has_alpha():
        return True
    n_ch = pb.get_n_channels()
    if n_ch < 4:
        return True
    pixels = pb.get_pixels()
    w = pb.get_width()
    h = pb.get_height()
    stride = pb.get_rowstride()
    row_bytes = w * n_ch
    visible = 0
    # Respect rowstride: subpixbufs keep parent rowstride, so only inspect [0 : w*n_ch] per row
    for y in range(0, h, 2):
        start = y * stride
        row = pixels[start : start + row_bytes]
        for a in row[3::n_ch]:
            if a > 24:
                visible += 1
                if visible >= 6:
                    return True
    return False


class SpriteSheetFrames:
    """Slices a Codex v1 (8x9) or v2 (8x11) spritesheet into scaled GdkPixbuf frames."""

    def __init__(
        self,
        sprite_path: Path,
        target_height: int = 112,
        sprite_version: Optional[int] = None,
    ) -> None:
        sheet = GdkPixbuf.Pixbuf.new_from_file(str(sprite_path))
        img_w = sheet.get_width()
        img_h = sheet.get_height()
        # Detect 9-row (v1, 1536x1872) vs 11-row (v2, 1536x2288) cleanly
        if sprite_version == 2 or img_h >= int(img_w * 1.35):
            atlas_rows = ATLAS_ROWS_V2
        else:
            atlas_rows = ATLAS_ROWS_V1

        cell_w = img_w // ATLAS_COLS
        cell_h = img_h // atlas_rows
        self.atlas_rows = atlas_rows
        self.cell_width = cell_w
        self.cell_height = cell_h

        scale = target_height / max(1, cell_h)
        out_w = max(1, int(round(cell_w * scale)))
        out_h = max(1, int(round(cell_h * scale)))
        self.frame_width = out_w
        self.frame_height = out_h

        self._rows: dict[str, list[GdkPixbuf.Pixbuf]] = {}
        for state_name, row_idx in STATE_TO_ROW.items():
            if row_idx >= atlas_rows:
                continue
            frames: list[GdkPixbuf.Pixbuf] = []
            for col_idx in range(ATLAS_COLS):
                sub = sheet.new_subpixbuf(
                    col_idx * cell_w, row_idx * cell_h, cell_w, cell_h
                ).copy()
                if _pixbuf_has_visible_pixels(sub):
                    scaled = sub.scale_simple(
                        out_w, out_h, GdkPixbuf.InterpType.BILINEAR
                    )
                    if scaled is not None:
                        frames.append(scaled)
            if frames:
                self._rows[state_name] = frames

    def get_frames(self, state: str) -> list[GdkPixbuf.Pixbuf]:
        return self._rows.get(state) or self._rows.get("idle") or []


@dataclass(frozen=True)
class StackCardItem:
    key: str
    kind: str  # "running" | "done" | "error" | "info"
    title: str
    subtitle: str = ""
    dismissible: bool = True
    opens_bb: bool = True
    thread_id: Optional[str] = None


class PetCompanionWindow:
    """Single unified transparent always-on-top window: Codex pet on top + stacked thread cards below."""

    def __init__(
        self,
        pet_id: str,
        on_select_pet: Callable[[str], None],
        on_open_bb: Callable[[Optional[str]], None],
        on_hide_requested: Callable[[], None],
        get_status_summary: Callable[[], str],
    ) -> None:
        self._on_select_pet = on_select_pet
        self._on_open_bb = on_open_bb
        self._on_hide_requested = on_hide_requested
        self._get_status_summary = get_status_summary

        self.pets: list[PetPackage] = discover_pets()
        self.current_pet: Optional[PetPackage] = None
        self.frames: Optional[SpriteSheetFrames] = None

        self._base_state: str = "idle"
        self._override_state: Optional[str] = None
        self._override_until: float = 0.0
        self._frame_idx: int = 0
        self._anim_timer_id: Optional[int] = None
        self._drag_started: bool = False
        self._press_x: float = 0.0
        self._press_y: float = 0.0
        self._drag_win_x: int = 0
        self._drag_win_y: int = 0

        # Live stacked items shown directly below the pet inside the SAME window
        self._running_cards: list[StackCardItem] = []
        self._notice_cards: list[StackCardItem] = []
        self._ambient_card: Optional[StackCardItem] = None
        self._hover_active: bool = False
        self._pinned_expanded: bool = False
        self._collapse_timer_id: Optional[int] = None

        self.win, self.sprite_img, self.stack_box = self._build_unified_window()
        # Keep alias for backwards compatibility with smoke checks
        self.stack_win = self.win

        self.load_pet(pet_id)

    def _build_unified_window(self) -> tuple[Gtk.Window, Gtk.Image, Gtk.Box]:
        win = Gtk.Window(title="Focus Anchor Pet")
        win.set_decorated(False)
        win.set_keep_above(True)
        win.set_skip_taskbar_hint(True)
        win.set_skip_pager_hint(True)
        win.set_resizable(False)
        # UTILITY + keep_above guarantees reliable Always-on-Top on GNOME Mutter X11
        win.set_type_hint(Gdk.WindowTypeHint.UTILITY)
        win.set_app_paintable(False)
        win.stick()

        screen = win.get_screen()
        visual = screen.get_rgba_visual() if screen else None
        if visual is not None:
            win.set_visual(visual)
        win.get_style_context().add_class("pet-transparent")

        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        root.set_size_request(268, -1)
        win.add(root)

        pet_event_box = Gtk.EventBox()
        pet_event_box.set_visible_window(False)
        pet_event_box.set_halign(Gtk.Align.END)
        pet_event_box.add_events(
            Gdk.EventMask.BUTTON_PRESS_MASK
            | Gdk.EventMask.BUTTON_RELEASE_MASK
            | Gdk.EventMask.BUTTON1_MOTION_MASK
        )
        pet_event_box.connect("button-press-event", self._on_button_press)
        pet_event_box.connect("motion-notify-event", self._on_motion_notify)
        pet_event_box.connect("button-release-event", self._on_button_release)

        sprite_img = Gtk.Image()
        sprite_img.set_size_request(112, 118)
        pet_event_box.add(sprite_img)
        root.pack_start(pet_event_box, False, False, 0)

        stack_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        stack_box.set_size_request(264, -1)
        root.pack_start(stack_box, False, False, 0)

        win.add_events(Gdk.EventMask.ENTER_NOTIFY_MASK | Gdk.EventMask.LEAVE_NOTIFY_MASK)
        win.connect("enter-notify-event", self._on_win_enter)
        win.connect("leave-notify-event", self._on_win_leave)
        return win, sprite_img, stack_box

    def _handle_open_bb(self, thread_id: Optional[str] = None) -> None:
        self._on_open_bb(thread_id)

    def load_pet(self, pet_id: str) -> bool:
        self.pets = discover_pets()
        if not self.pets:
            self.current_pet = None
            self.frames = None
            return False
        chosen = next((p for p in self.pets if p.id == pet_id), self.pets[0])
        try:
            self.frames = SpriteSheetFrames(
                chosen.spritesheet_path,
                target_height=112,
                sprite_version=chosen.sprite_version,
            )
            self.current_pet = chosen
            self._frame_idx = 0
            self.sprite_img.set_size_request(
                self.frames.frame_width, self.frames.frame_height
            )
            self.win.set_tooltip_text(
                f"{chosen.display_name} — hover/klik: buka stack · drag: geser · klik kanan: ganti pet"
            )
            self._render_current_frame()
            self.win.resize(1, 1)
            return True
        except Exception:
            return False

    def show(self) -> None:
        if self.frames is None:
            return
        self.win.show_all()
        self._rebuild_stack_ui()
        GLib.idle_add(self._position_default)
        if self._anim_timer_id is None:
            self._anim_timer_id = GLib.timeout_add(160, self._on_anim_tick)

    def hide(self) -> None:
        self.win.hide()
        if self._anim_timer_id is not None:
            GLib.source_remove(self._anim_timer_id)
            self._anim_timer_id = None

    def destroy(self) -> None:
        self.hide()
        self.win.destroy()

    def is_visible(self) -> bool:
        return self.win.get_visible()

    def window_xids(self) -> set[int]:
        ids: set[int] = set()
        gdk_w = self.win.get_window()
        if gdk_w is not None:
            try:
                ids.add(int(gdk_w.get_xid()))
            except AttributeError:
                pass
        return ids

    def _position_default(self) -> bool:
        display = Gdk.Display.get_default()
        if display:
            monitor = display.get_primary_monitor() or display.get_monitor(0)
            if monitor:
                geom = monitor.get_workarea()
                w = 272
                h = (self.frames.frame_height if self.frames else 118) + 120
                x = geom.x + geom.width - w - 20
                y = max(geom.y + 80, geom.y + geom.height - h - 120)
                self.win.move(x, y)
        return False

    def set_base_state(self, state: str) -> None:
        if state in STATE_TO_ROW and state != self._base_state:
            self._base_state = state
            self._frame_idx = 0

    def set_running_threads(self, items: list[StackCardItem]) -> None:
        self._running_cards = items[:4]
        self._rebuild_stack_ui()

    def push_notice(
        self,
        item: StackCardItem,
        reaction_state: Optional[str] = None,
        reaction_seconds: float = 5.0,
    ) -> None:
        self._notice_cards = [c for c in self._notice_cards if c.key != item.key]
        self._notice_cards.insert(0, item)
        del self._notice_cards[4:]
        if reaction_state and reaction_state in STATE_TO_ROW:
            self._override_state = reaction_state
            self._override_until = time.monotonic() + reaction_seconds
            self._frame_idx = 0
        self._rebuild_stack_ui()

    def dismiss_notice(self, key: str) -> None:
        self._notice_cards = [c for c in self._notice_cards if c.key != key]
        self._rebuild_stack_ui()

    def trigger_reaction(
        self,
        state: str,
        message: Optional[str] = None,
        duration_seconds: float = 4.0,
        bubble_seconds: float = 6.0,
        bubble_style: str = "normal",
    ) -> None:
        if state in STATE_TO_ROW:
            self._override_state = state
            self._override_until = time.monotonic() + duration_seconds
            self._frame_idx = 0
        if message:
            kind = "done" if bubble_style == "done" else ("error" if bubble_style == "error" else "info")
            key = f"react:{int(time.monotonic() * 1000)}"
            self.push_notice(
                StackCardItem(key=key, kind=kind, title=message, dismissible=True, opens_bb=False)
            )
            if bubble_seconds > 0:
                GLib.timeout_add(int(bubble_seconds * 1000), lambda k=key: (self.dismiss_notice(k), False)[1])

    def set_ambient_card(self, item: Optional[StackCardItem]) -> None:
        self._ambient_card = item
        self._rebuild_stack_ui()

    def is_expanded(self) -> bool:
        return self._pinned_expanded or self._hover_active

    def _cancel_collapse_timer(self) -> None:
        if self._collapse_timer_id is not None:
            GLib.source_remove(self._collapse_timer_id)
            self._collapse_timer_id = None

    def _schedule_collapse_check(self) -> None:
        self._cancel_collapse_timer()
        self._collapse_timer_id = GLib.timeout_add(350, self._on_collapse_check)

    def _on_collapse_check(self) -> bool:
        self._collapse_timer_id = None
        if not self.is_expanded():
            self._rebuild_stack_ui()
        return False

    def _on_win_enter(self, *_args) -> bool:
        self._hover_active = True
        self._cancel_collapse_timer()
        self._rebuild_stack_ui()
        return False

    def _on_win_leave(self, _w, event: Gdk.EventCrossing) -> bool:
        if event.detail == Gdk.NotifyType.INFERIOR:
            return False
        self._hover_active = False
        self._schedule_collapse_check()
        return False

    def _all_stack_cards(self) -> list[StackCardItem]:
        cards: list[StackCardItem] = []
        cards.extend(self._running_cards)
        cards.extend(self._notice_cards)
        if self._ambient_card is not None:
            cards.append(self._ambient_card)
        return cards[:6]

    def _rebuild_stack_ui(self) -> bool:
        for child in self.stack_box.get_children():
            self.stack_box.remove(child)

        cards = self._all_stack_cards()
        if not cards or not self.is_visible():
            self.stack_box.hide()
            self.win.resize(1, 1)
            return False

        expanded = self.is_expanded()
        if expanded or len(cards) == 1:
            self.stack_box.set_spacing(6)
            for item in cards:
                self.stack_box.pack_start(
                    self._build_card_widget(item, extra_count=0), False, False, 0
                )
        else:
            # Collapsed Codex-style stacked deck: top card + subtle peek layers underneath
            self.stack_box.set_spacing(0)
            extra = len(cards) - 1
            self.stack_box.pack_start(
                self._build_card_widget(cards[0], extra_count=extra), False, False, 0
            )
            peek1 = Gtk.Box()
            peek1.get_style_context().add_class("pet-deck-peek-1")
            self.stack_box.pack_start(peek1, False, False, 0)
            if extra >= 2:
                peek2 = Gtk.Box()
                peek2.get_style_context().add_class("pet-deck-peek-2")
                self.stack_box.pack_start(peek2, False, False, 0)

        self.stack_box.show_all()
        self.win.resize(1, 1)
        return False

    def _build_card_widget(self, item: StackCardItem, extra_count: int = 0) -> Gtk.Box:
        card = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        card.get_style_context().add_class("pet-stack-card")
        card.get_style_context().add_class(item.kind)

        icon_map = {"running": "⚙", "done": "✓", "error": "⚠", "info": "•"}
        prefix = icon_map.get(item.kind, "•")

        text_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        title_lbl = Gtk.Label(label=f"{prefix} {item.title}", xalign=0)
        title_lbl.get_style_context().add_class("pet-stack-title")
        title_lbl.set_ellipsize(Pango.EllipsizeMode.END)
        title_lbl.set_max_width_chars(28)
        title_lbl.set_tooltip_text(item.title)
        text_box.pack_start(title_lbl, False, False, 0)

        if item.subtitle:
            sub_lbl = Gtk.Label(label=item.subtitle, xalign=0)
            sub_lbl.get_style_context().add_class("pet-stack-sub")
            sub_lbl.set_ellipsize(Pango.EllipsizeMode.END)
            sub_lbl.set_max_width_chars(30)
            text_box.pack_start(sub_lbl, False, False, 0)

        open_btn = Gtk.Button()
        open_btn.set_relief(Gtk.ReliefStyle.NONE)
        open_btn.get_style_context().add_class("pet-card-open")
        open_btn.add(text_box)

        def on_card_click(*_):
            if extra_count > 0 and not self.is_expanded():
                self._pinned_expanded = True
                self._rebuild_stack_ui()
                return
            if item.opens_bb:
                self._handle_open_bb(item.thread_id)
            if item.dismissible:
                self.dismiss_notice(item.key)

        open_btn.connect("clicked", on_card_click)
        card.pack_start(open_btn, True, True, 0)

        if extra_count > 0:
            cnt_lbl = Gtk.Label(label=f"+{extra_count}")
            cnt_lbl.get_style_context().add_class("pet-stack-count")
            cnt_lbl.set_valign(Gtk.Align.CENTER)
            card.pack_end(cnt_lbl, False, False, 0)
        elif item.dismissible:
            btn_x = Gtk.Button(label="×")
            btn_x.set_relief(Gtk.ReliefStyle.NONE)
            btn_x.get_style_context().add_class("pet-card-dismiss")
            btn_x.set_valign(Gtk.Align.START)
            btn_x.connect("clicked", lambda *_: self.dismiss_notice(item.key))
            card.pack_end(btn_x, False, False, 0)

        return card

    def _active_state(self) -> str:
        if self._override_state and time.monotonic() < self._override_until:
            return self._override_state
        self._override_state = None
        return self._base_state

    def _render_current_frame(self) -> None:
        if self.frames is None:
            return
        frames = self.frames.get_frames(self._active_state())
        if frames:
            self.sprite_img.set_from_pixbuf(frames[self._frame_idx % len(frames)])

    def _on_anim_tick(self) -> bool:
        if self.frames is None or not self.win.get_visible():
            return True
        frames = self.frames.get_frames(self._active_state())
        if frames:
            self._frame_idx = (self._frame_idx + 1) % len(frames)
            self._render_current_frame()
        return True

    def _on_button_press(self, _widget, event: Gdk.EventButton) -> bool:
        if event.button == 3:
            self._open_context_menu(event)
            return True
        if event.button == 1:
            self._press_x = event.x_root
            self._press_y = event.y_root
            self._drag_win_x, self._drag_win_y = self.win.get_position()
            self._drag_started = False
            return True
        return False

    def _on_motion_notify(self, _widget, event: Gdk.EventMotion) -> bool:
        if (event.state & Gdk.ModifierType.BUTTON1_MASK) and not self._drag_started:
            dx = abs(event.x_root - self._press_x)
            dy = abs(event.y_root - self._press_y)
            if dx >= 4 or dy >= 4:
                self._drag_started = True
                # begin_move_drag works on both X11 and Wayland (win.move is ignored on Wayland)
                self.win.begin_move_drag(1, int(self._press_x), int(self._press_y), event.time)
                return True
        return False

    def _on_button_release(self, _widget: Gtk.Window, event: Gdk.EventButton) -> bool:
        if event.button == 1 and not self._drag_started:
            dx = abs(event.x_root - self._press_x)
            dy = abs(event.y_root - self._press_y)
            if dx < 6 and dy < 6:
                self._pinned_expanded = not self._pinned_expanded
                self._rebuild_stack_ui()
        self._drag_started = False
        return True

    def _open_context_menu(self, event: Gdk.EventButton) -> None:
        menu = Gtk.Menu()

        move_item = Gtk.MenuItem(label="Geser posisi pet (atau Shift+Drag)")
        move_item.connect(
            "activate",
            lambda *_: self.win.begin_move_drag(
                1, int(event.x_root), int(event.y_root), event.time
            ),
        )
        menu.append(move_item)

        bb_item = Gtk.MenuItem(label="Buka jendela BB")
        bb_item.connect("activate", lambda *_: self._handle_open_bb())
        menu.append(bb_item)

        menu.append(Gtk.SeparatorMenuItem())

        # Pet picker submenu
        self.pets = discover_pets()
        for pkg in self.pets:
            prefix = "● " if (self.current_pet and pkg.id == self.current_pet.id) else "   "
            item = Gtk.MenuItem(label=f"{prefix}{pkg.display_name}")
            item.connect("activate", lambda *_, pid=pkg.id: self._select_pet(pid))
            menu.append(item)

        menu.append(Gtk.SeparatorMenuItem())
        hide_item = Gtk.MenuItem(label="Sembunyikan Pet")
        hide_item.connect("activate", lambda *_: self._on_hide_requested())
        menu.append(hide_item)

        menu.show_all()
        menu.popup_at_pointer(event)

    def _select_pet(self, pet_id: str) -> None:
        if self.load_pet(pet_id):
            self._on_select_pet(pet_id)
            self.trigger_reaction("waving", f"Halo! {self.current_pet.display_name} siap menemani.", 3.0, 4.0)

"""Zero-dependency X11 active window inspection and EWMH window activation."""

from __future__ import annotations

import ctypes
import ctypes.util
import re
import subprocess
from dataclasses import dataclass
from typing import Optional


@dataclass(frozen=True)
class WindowInfo:
    window_id: int
    wm_class: str
    title: str

    @property
    def searchable_text(self) -> str:
        return f"{self.wm_class} {self.title}".lower()

    @property
    def short_label(self) -> str:
        if self.title:
            return self.title[:48] + ("…" if len(self.title) > 48 else "")
        return self.wm_class or hex(self.window_id)


_HEX_RE = re.compile(r"0x[0-9a-fA-F]+")
_QUOTED_RE = re.compile(r'"((?:[^"\\]|\\.)*)"')


def _run_xprop(args: list[str]) -> str:
    try:
        proc = subprocess.run(
            ["xprop", *args],
            capture_output=True,
            text=True,
            timeout=1.5,
            check=False,
        )
        return proc.stdout if proc.returncode == 0 else ""
    except (OSError, subprocess.SubprocessError):
        return ""


def get_active_window() -> Optional[WindowInfo]:
    """Read the currently focused X11 window ID, WM_CLASS, and title via xprop."""
    root_out = _run_xprop(["-root", "_NET_ACTIVE_WINDOW"])
    match = _HEX_RE.search(root_out)
    if not match:
        return None
    win_id = int(match.group(0), 16)
    if win_id == 0:
        return None

    info_out = _run_xprop(["-id", hex(win_id), "WM_CLASS", "_NET_WM_NAME", "WM_NAME"])
    wm_class = ""
    utf8_title = ""
    legacy_title = ""

    for line in info_out.splitlines():
        if line.startswith("WM_CLASS("):
            parts = _QUOTED_RE.findall(line)
            wm_class = " ".join(parts)
        elif line.startswith("_NET_WM_NAME("):
            parts = _QUOTED_RE.findall(line)
            if parts:
                utf8_title = bytes(parts[0], "utf-8").decode("unicode_escape", errors="replace")
        elif line.startswith("WM_NAME("):
            parts = _QUOTED_RE.findall(line)
            if parts:
                legacy_title = bytes(parts[0], "utf-8").decode("unicode_escape", errors="replace")

    title = utf8_title or legacy_title
    return WindowInfo(window_id=win_id, wm_class=wm_class, title=title)


# --- EWMH _NET_ACTIVE_WINDOW activation via libX11 ---

_SUBSTRUCTURE_REDIRECT_MASK = 1 << 20
_SUBSTRUCTURE_NOTIFY_MASK = 1 << 19
_CLIENT_MESSAGE = 33


class _XClientMessageData(ctypes.Union):
    _fields_ = [("b", ctypes.c_char * 20), ("s", ctypes.c_short * 10), ("l", ctypes.c_long * 5)]


class _XClientMessageEvent(ctypes.Structure):
    _fields_ = [
        ("type", ctypes.c_int),
        ("serial", ctypes.c_ulong),
        ("send_event", ctypes.c_int),
        ("display", ctypes.c_void_p),
        ("window", ctypes.c_ulong),
        ("message_type", ctypes.c_ulong),
        ("format", ctypes.c_int),
        ("data", _XClientMessageData),
    ]


class _XEvent(ctypes.Union):
    _fields_ = [("xclient", _XClientMessageEvent), ("pad", ctypes.c_long * 24)]


def activate_window(window_id: int) -> bool:
    """Bring an existing X11 window to focus using EWMH _NET_ACTIVE_WINDOW."""
    if not window_id:
        return False
    lib_name = ctypes.util.find_library("X11")
    if not lib_name:
        return False
    try:
        x11 = ctypes.cdll.LoadLibrary(lib_name)
        x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
        x11.XOpenDisplay.restype = ctypes.c_void_p
        x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
        x11.XDefaultRootWindow.restype = ctypes.c_ulong
        x11.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
        x11.XInternAtom.restype = ctypes.c_ulong
        x11.XSendEvent.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.c_int,
            ctypes.c_long,
            ctypes.POINTER(_XEvent),
        ]
        x11.XSendEvent.restype = ctypes.c_int
        x11.XFlush.argtypes = [ctypes.c_void_p]
        x11.XCloseDisplay.argtypes = [ctypes.c_void_p]

        dpy = x11.XOpenDisplay(None)
        if not dpy:
            return False
        try:
            root = x11.XDefaultRootWindow(dpy)
            atom = x11.XInternAtom(dpy, b"_NET_ACTIVE_WINDOW", 0)
            ev = _XEvent()
            ev.xclient.type = _CLIENT_MESSAGE
            ev.xclient.window = window_id
            ev.xclient.message_type = atom
            ev.xclient.format = 32
            # source indication = 2 (pager / user tool), timestamp = 0 (CurrentTime)
            ev.xclient.data.l[0] = 2
            ev.xclient.data.l[1] = 0
            ev.xclient.data.l[2] = 0
            ev.xclient.data.l[3] = 0
            ev.xclient.data.l[4] = 0

            mask = _SUBSTRUCTURE_REDIRECT_MASK | _SUBSTRUCTURE_NOTIFY_MASK
            x11.XSendEvent(dpy, root, 0, mask, ctypes.byref(ev))
            x11.XFlush(dpy)
            return True
        finally:
            x11.XCloseDisplay(dpy)
    except OSError:
        return False

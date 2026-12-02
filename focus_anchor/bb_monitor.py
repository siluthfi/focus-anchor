"""Background monitor for local BB threads via the Focus Anchor BB plugin bridge file."""

from __future__ import annotations

import json
import os
import re
import subprocess
import threading
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Optional


@dataclass(frozen=True)
class BBThreadSummary:
    id: str
    title: str
    status: str  # "active" | "idle" | "error"
    updated_at: str = ""


@dataclass(frozen=True)
class BBMonitorSnapshot:
    active: tuple[BBThreadSummary, ...]
    newly_finished: tuple[BBThreadSummary, ...]
    newly_errored: tuple[BBThreadSummary, ...]
    recent_finished: tuple[BBThreadSummary, ...]
    recent_threads: tuple[BBThreadSummary, ...] = ()
    available: bool = True


def default_bridge_path() -> Path:
    env_path = os.environ.get("FOCUS_ANCHOR_BB_STATE")
    if env_path:
        return Path(env_path)
    cache_dir = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
    return cache_dir / "focus-anchor-bb.json"


def default_open_config_path() -> Path:
    config_dir = Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config"))
    return config_dir / "focus-anchor" / "bb-open.json"


def open_bb_thread(thread_id: str) -> None:
    """Ask the Focus Anchor BB plugin to open a specific thread in the active BB client."""
    if not thread_id or not re.match(r"^thr_[a-zA-Z0-9_-]+$", thread_id):
        return
    cfg_path = default_open_config_path()
    bridge_path = default_bridge_path()
    if not cfg_path.is_file():
        return
    try:
        cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
        token = str(cfg.get("token") or "").strip()
        ssh_host = str(cfg.get("sshHost") or "").strip()
        if not token:
            return
        loopback = ""
        if bridge_path.is_file():
            bridge = json.loads(bridge_path.read_text(encoding="utf-8"))
            loopback = str(bridge.get("loopbackBaseUrl") or "").rstrip("/")
        if not loopback:
            return
        endpoint = f"{loopback}/api/v1/plugins/focus-anchor/http/open"
    except (OSError, ValueError):
        return

    def _send() -> None:
        # Pass header & body via curl -K - on stdin so token never appears in argv/ps
        curl_cfg = (
            f'url = "{endpoint}"\n'
            f'request = "POST"\n'
            f'header = "Content-Type: application/json"\n'
            f'header = "x-bb-plugin-token: {token}"\n'
            f'data = "{{\\"threadId\\":\\"{thread_id}\\"}}"\n'
        )
        cmd = (
            ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=4", ssh_host, "curl -sS -m 5 -K -"]
            if ssh_host
            else ["curl", "-sS", "-m", "5", "-K", "-"]
        )
        try:
            subprocess.run(
                cmd,
                input=curl_cfg,
                text=True,
                capture_output=True,
                timeout=8.0,
                check=False,
            )
        except (OSError, subprocess.SubprocessError):
            pass

    threading.Thread(target=_send, daemon=True).start()


def _parse_entry(entry: dict, fallback_status: str) -> Optional[BBThreadSummary]:
    if not isinstance(entry, dict):
        return None
    tid = str(entry.get("id") or "")
    if not tid:
        return None
    title = (entry.get("title") or "").strip() or f"Thread {tid[:10]}"
    status = str(entry.get("status") or fallback_status).lower()
    updated_at = str(entry.get("updatedAt") or "")
    return BBThreadSummary(id=tid, title=title, status=status, updated_at=updated_at)


def parse_threads_json(raw_json: str) -> list[BBThreadSummary]:
    data = json.loads(raw_json)
    if not isinstance(data, list):
        return []
    out: list[BBThreadSummary] = []
    for entry in data:
        item = _parse_entry(entry, "idle")
        if item is not None:
            out.append(item)
    return out


class BBStateTracker:
    """Pure state-diff tracker for BB thread transitions (active -> idle / error)."""

    def __init__(self, max_recent: int = 6) -> None:
        self._initialized = False
        self._prev_statuses: dict[str, str] = {}
        self._seen_finished_keys: set[tuple[str, str]] = set()
        self._seen_errored_keys: set[tuple[str, str]] = set()
        self._recent_finished: list[BBThreadSummary] = []
        self._max_recent = max_recent

    def update(self, threads: list[BBThreadSummary]) -> BBMonitorSnapshot:
        active = tuple(t for t in threads if t.status == "active")
        newly_finished: list[BBThreadSummary] = []
        newly_errored: list[BBThreadSummary] = []

        if self._initialized:
            for t in threads:
                prev = self._prev_statuses.get(t.id)
                if prev == "active" and t.status == "idle":
                    newly_finished.append(t)
                    self._push_recent(t)
                elif prev == "active" and t.status == "error":
                    newly_errored.append(t)
        else:
            self._initialized = True

        self._prev_statuses = {t.id: t.status for t in threads}
        return BBMonitorSnapshot(
            active=active,
            newly_finished=tuple(newly_finished),
            newly_errored=tuple(newly_errored),
            recent_finished=tuple(self._recent_finished),
            available=True,
        )

    def update_from_bridge(self, payload: dict) -> BBMonitorSnapshot:
        active_list = [
            item
            for entry in (payload.get("active") or [])
            if (item := _parse_entry(entry, "active")) is not None
        ]
        finished_list = [
            item
            for entry in (payload.get("recentFinished") or [])
            if (item := _parse_entry(entry, "idle")) is not None
        ]
        errored_list = [
            item
            for entry in (payload.get("recentErrored") or [])
            if (item := _parse_entry(entry, "error")) is not None
        ]
        recent_all = [
            item
            for entry in (payload.get("recentThreads") or [])
            if (item := _parse_entry(entry, "idle")) is not None
        ]

        newly_finished: list[BBThreadSummary] = []
        newly_errored: list[BBThreadSummary] = []

        for item in finished_list:
            key = (item.id, item.updated_at)
            if key not in self._seen_finished_keys:
                self._seen_finished_keys.add(key)
                if self._initialized:
                    newly_finished.append(item)

        for item in errored_list:
            key = (item.id, item.updated_at)
            if key not in self._seen_errored_keys:
                self._seen_errored_keys.add(key)
                if self._initialized:
                    newly_errored.append(item)

        self._initialized = True
        self._recent_finished = finished_list[: self._max_recent]

        return BBMonitorSnapshot(
            active=tuple(active_list),
            newly_finished=tuple(newly_finished),
            newly_errored=tuple(newly_errored),
            recent_finished=tuple(self._recent_finished),
            recent_threads=tuple(recent_all),
            available=True,
        )

    def _push_recent(self, thread: BBThreadSummary) -> None:
        self._recent_finished = [t for t in self._recent_finished if t.id != thread.id]
        self._recent_finished.insert(0, thread)
        del self._recent_finished[self._max_recent :]


class BBMonitor:
    """Watches ~/.cache/focus-anchor-bb.json written in real time by bb-plugin-focus-anchor."""

    def __init__(
        self,
        on_snapshot: Callable[[BBMonitorSnapshot], None],
        interval_seconds: float = 1.0,
        bridge_path: Optional[Path] = None,
    ) -> None:
        self._on_snapshot = on_snapshot
        self._interval = max(0.5, interval_seconds)
        self._bridge_path = bridge_path or default_bridge_path()
        self._tracker = BBStateTracker()
        self._stop = threading.Event()
        self._thread: Optional[threading.Thread] = None
        self._last_mtime_ns: int = -1
        self.enabled: bool = True

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop.clear()
        self._thread = threading.Thread(target=self._loop, daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()

    def _loop(self) -> None:
        while not self._stop.is_set():
            if self.enabled:
                snap = self._poll_bridge()
                if snap is not None:
                    self._on_snapshot(snap)
            self._stop.wait(self._interval)

    def _poll_bridge(self) -> Optional[BBMonitorSnapshot]:
        try:
            st = self._bridge_path.stat()
        except OSError:
            return None
        if st.st_mtime_ns == self._last_mtime_ns:
            return None
        try:
            payload = json.loads(self._bridge_path.read_text(encoding="utf-8"))
            if not isinstance(payload, dict):
                return None
            self._last_mtime_ns = st.st_mtime_ns
            return self._tracker.update_from_bridge(payload)
        except (OSError, ValueError):
            return None


_HEX_RE = re.compile(r"0x[0-9a-fA-F]+")


def find_bb_window_id() -> Optional[int]:
    """Find an open GetBB Desktop window (or BB browser tab) on X11."""
    try:
        root_out = subprocess.run(
            ["xprop", "-root", "_NET_CLIENT_LIST"],
            capture_output=True,
            text=True,
            timeout=1.5,
            check=False,
        ).stdout
    except (OSError, subprocess.SubprocessError):
        return None

    browser_fallback: Optional[int] = None
    for hex_id in _HEX_RE.findall(root_out):
        try:
            info = subprocess.run(
                ["xprop", "-id", hex_id, "WM_CLASS", "_NET_WM_NAME"],
                capture_output=True,
                text=True,
                timeout=1.0,
                check=False,
            ).stdout.lower()
        except (OSError, subprocess.SubprocessError):
            continue
        win_id = int(hex_id, 16)
        if "bb-desktop" in info:
            return win_id
        if browser_fallback is None and ("getbb.app" in info or "bb —" in info):
            browser_fallback = win_id
    return browser_fallback

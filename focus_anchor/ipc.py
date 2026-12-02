"""Local Unix-socket IPC so `focus-anchor --capture` talks instantly to a running instance."""

from __future__ import annotations

import os
import socket
import threading
from pathlib import Path
from typing import Callable


def socket_path() -> Path:
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    base = Path(runtime) if runtime else Path("/tmp")
    return base / f"focus-anchor-{os.getuid()}.sock"


def send_command(command: str, timeout: float = 0.5) -> bool:
    path = socket_path()
    if not path.exists():
        return False
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.settimeout(timeout)
            sock.connect(str(path))
            sock.sendall((command.strip() + "\n").encode("utf-8"))
        return True
    except OSError:
        return False


class IPCServer:
    def __init__(self, on_command: Callable[[str], None]) -> None:
        self._on_command = on_command
        self._stop = threading.Event()
        self._sock: socket.socket | None = None
        self._thread: threading.Thread | None = None
        self._path = socket_path()

    def start(self) -> None:
        if self._path.exists():
            try:
                self._path.unlink()
            except OSError:
                pass
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.bind(str(self._path))
        sock.listen(5)
        sock.settimeout(0.5)
        self._sock = sock
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._thread.start()

    def _serve(self) -> None:
        assert self._sock is not None
        while not self._stop.is_set():
            try:
                conn, _ = self._sock.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            with conn:
                try:
                    data = conn.recv(1024).decode("utf-8", errors="ignore").strip()
                    if data:
                        self._on_command(data)
                except OSError:
                    pass

    def stop(self) -> None:
        self._stop.set()
        if self._sock:
            try:
                self._sock.close()
            except OSError:
                pass
        if self._path.exists():
            try:
                self._path.unlink()
            except OSError:
                pass

"""SQLite persistence for Focus Anchor tasks, strict daily queue, context stack, and settings."""

from __future__ import annotations

import os
import re
import sqlite3
from dataclasses import dataclass
from datetime import datetime, timedelta
from pathlib import Path
from typing import Optional

DEFAULT_SETTINGS: dict[str, str] = {
    "timebox_minutes": "25",
    "chat_detour_seconds": "120",
    "entertainment_detour_seconds": "20",
    "chat_keywords": "discord,whatsapp,web.whatsapp,telegram,slack",
    "entertainment_keywords": (
        "youtube,tiktok,instagram,twitter,x.com,reddit,facebook,netflix,twitch,shorts"
    ),
    "guard_enabled": "1",
    "pet_enabled": "1",
    "pet_id": "nezukocoder",
    "bb_monitor_enabled": "1",
    "max_active_today": "3",
}


@dataclass
class Task:
    id: int
    title: str
    kind: str  # "support" | "major"
    next_step: str
    bucket: str  # "today" | "inbox" | "done"
    position: int
    due_time: str
    last_work_window_id: Optional[int]
    last_work_window_title: str
    created_at: str
    completed_at: Optional[str]
    description: str = ""
    done_problem: str = ""
    done_solution: str = ""
    done_action: str = ""


@dataclass
class TaskThreadLink:
    id: int
    task_id: int
    thread_id: str
    thread_title: str
    created_at: str


@dataclass
class Subtask:
    id: int
    task_id: int
    title: str
    is_done: bool
    created_at: str
    completed_at: Optional[str]


_THREAD_ID_RE = re.compile(r"(thr_[a-zA-Z0-9_-]+)")


def extract_thread_id(raw: str) -> Optional[str]:
    """Extract a BB thread ID from raw ID, @thread:thr_..., or a getbb.app URL."""
    m = _THREAD_ID_RE.search(raw or "")
    return m.group(1) if m else None


def default_db_path() -> Path:
    env_path = os.environ.get("FOCUS_ANCHOR_DB")
    if env_path:
        return Path(env_path)
    base = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local" / "share"))
    return base / "focus-anchor" / "data.db"


class TaskStore:
    def __init__(self, db_path: Optional[Path] = None) -> None:
        self.db_path = db_path or default_db_path()
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self.conn = sqlite3.connect(str(self.db_path), check_same_thread=False)
        self.conn.row_factory = sqlite3.Row
        self._init_schema()

    def _init_schema(self) -> None:
        cur = self.conn.cursor()
        cur.executescript(
            """
            CREATE TABLE IF NOT EXISTS tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                kind TEXT NOT NULL DEFAULT 'support',
                next_step TEXT NOT NULL DEFAULT '',
                bucket TEXT NOT NULL DEFAULT 'today',
                position INTEGER NOT NULL DEFAULT 0,
                due_time TEXT NOT NULL DEFAULT '',
                last_work_window_id INTEGER,
                last_work_window_title TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                completed_at TEXT,
                done_problem TEXT NOT NULL DEFAULT '',
                done_solution TEXT NOT NULL DEFAULT '',
                done_action TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS interrupt_stack (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS task_threads (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id INTEGER NOT NULL,
                thread_id TEXT NOT NULL,
                thread_title TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                UNIQUE(task_id, thread_id),
                FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS subtasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id INTEGER NOT NULL,
                title TEXT NOT NULL,
                is_done INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                completed_at TEXT,
                FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
            );
            """
        )
        # Lightweight migrations for existing databases
        cols = {
            r["name"]
            for r in cur.execute("PRAGMA table_info(tasks)").fetchall()
        }
        for col_name in ("description", "done_problem", "done_solution", "done_action"):
            if col_name not in cols:
                cur.execute(
                    f"ALTER TABLE tasks ADD COLUMN {col_name} TEXT NOT NULL DEFAULT ''"
                )

        for k, v in DEFAULT_SETTINGS.items():
            cur.execute(
                "INSERT OR IGNORE INTO settings (key, value) VALUES (?, ?)", (k, v)
            )
        self.conn.commit()

    def close(self) -> None:
        self.conn.close()

    @staticmethod
    def _now() -> str:
        return datetime.now().isoformat(timespec="seconds")

    @staticmethod
    def _row_to_task(row: sqlite3.Row) -> Task:
        keys = row.keys()
        return Task(
            id=row["id"],
            title=row["title"],
            description=row["description"] if "description" in keys else "",
            kind=row["kind"],
            next_step=row["next_step"],
            bucket=row["bucket"],
            position=row["position"],
            due_time=row["due_time"],
            last_work_window_id=row["last_work_window_id"],
            last_work_window_title=row["last_work_window_title"],
            created_at=row["created_at"],
            completed_at=row["completed_at"],
            done_problem=row["done_problem"] if "done_problem" in keys else "",
            done_solution=row["done_solution"] if "done_solution" in keys else "",
            done_action=row["done_action"] if "done_action" in keys else "",
        )

    # --- Settings ---

    def get_setting(self, key: str) -> str:
        row = self.conn.execute(
            "SELECT value FROM settings WHERE key = ?", (key,)
        ).fetchone()
        if row:
            return row["value"]
        return DEFAULT_SETTINGS.get(key, "")

    def get_int_setting(self, key: str, fallback: int) -> int:
        try:
            return max(1, int(self.get_setting(key)))
        except ValueError:
            return fallback

    def get_bool_setting(self, key: str) -> bool:
        return self.get_setting(key).strip().lower() in ("1", "true", "yes", "on")

    def get_keywords(self, key: str) -> list[str]:
        raw = self.get_setting(key)
        return [item.strip().lower() for item in raw.split(",") if item.strip()]

    def set_setting(self, key: str, value: str) -> None:
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?, ?) "
            "ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, value),
        )
        self.conn.commit()

    # --- Tasks ---

    def _next_position(self, bucket: str) -> int:
        row = self.conn.execute(
            "SELECT COALESCE(MAX(position), 0) AS max_pos FROM tasks WHERE bucket = ?",
            (bucket,),
        ).fetchone()
        return int(row["max_pos"]) + 10

    def _min_position(self, bucket: str) -> int:
        row = self.conn.execute(
            "SELECT COALESCE(MIN(position), 10) AS min_pos FROM tasks WHERE bucket = ?",
            (bucket,),
        ).fetchone()
        return int(row["min_pos"]) - 10

    def add_task(
        self,
        title: str,
        kind: str = "support",
        next_step: str = "",
        bucket: str = "today",
        due_time: str = "",
        at_top: bool = False,
        description: str = "",
    ) -> Task:
        clean_title = title.strip()
        if not clean_title:
            raise ValueError("Task title cannot be empty")
        kind = "major" if kind == "major" else "support"
        bucket = bucket if bucket in ("today", "inbox") else "today"
        pos = self._min_position(bucket) if at_top else self._next_position(bucket)
        cur = self.conn.execute(
            """
            INSERT INTO tasks (title, description, kind, next_step, bucket, position, due_time, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                clean_title,
                description.strip(),
                kind,
                next_step.strip(),
                bucket,
                pos,
                due_time.strip(),
                self._now(),
            ),
        )
        self.conn.commit()
        task = self.get_task(int(cur.lastrowid))
        assert task is not None
        return task

    def get_task(self, task_id: int) -> Optional[Task]:
        row = self.conn.execute(
            "SELECT * FROM tasks WHERE id = ?", (task_id,)
        ).fetchone()
        return self._row_to_task(row) if row else None

    def list_tasks(self, bucket: str = "today") -> list[Task]:
        order = "position ASC, id ASC" if bucket != "done" else "completed_at DESC, id DESC"
        rows = self.conn.execute(
            f"SELECT * FROM tasks WHERE bucket = ? ORDER BY {order}", (bucket,)
        ).fetchall()
        return [self._row_to_task(r) for r in rows]

    def list_completed_since(self, since: Optional[datetime] = None) -> list[Task]:
        if since is None:
            return self.list_tasks("done")
        cutoff = since.isoformat(timespec="seconds")
        rows = self.conn.execute(
            "SELECT * FROM tasks WHERE bucket = 'done' AND completed_at >= ? "
            "ORDER BY completed_at DESC, id DESC",
            (cutoff,),
        ).fetchall()
        return [self._row_to_task(r) for r in rows]

    @staticmethod
    def start_of_week(now: Optional[datetime] = None) -> datetime:
        ref = now or datetime.now()
        monday = ref - timedelta(days=ref.weekday())
        return monday.replace(hour=0, minute=0, second=0, microsecond=0)

    @staticmethod
    def start_of_today(now: Optional[datetime] = None) -> datetime:
        ref = now or datetime.now()
        return ref.replace(hour=0, minute=0, second=0, microsecond=0)

    def format_completed_markdown(self, scope: str = "week", now: Optional[datetime] = None) -> str:
        ref = now or datetime.now()
        if scope == "today":
            since = self.start_of_today(ref)
            heading = f"# Catatan Selesai — Hari Ini ({ref.strftime('%Y-%m-%d')})"
        elif scope == "all":
            since = None
            heading = "# Catatan Selesai — Semua Riwayat"
        else:
            since = self.start_of_week(ref)
            iso_year, iso_week, _ = ref.isocalendar()
            heading = f"# Catatan Selesai — Minggu Ini ({iso_year}-W{iso_week:02d})"

        tasks = self.list_completed_since(since)
        if not tasks:
            return f"{heading}\n\n_(Belum ada task yang selesai pada periode ini.)_\n"

        grouped: dict[str, list[Task]] = {}
        for t in tasks:
            day_key = (t.completed_at or "")[:10] or "Tanpa tanggal"
            grouped.setdefault(day_key, []).append(t)

        lines = [heading, f"\nTotal selesai: **{len(tasks)} task**\n"]
        for day_key, items in grouped.items():
            lines.append(f"## {day_key} ({len(items)})")
            for t in items:
                hhmm = (t.completed_at or "")[11:16]
                tag = "Major" if t.kind == "major" else "Support"
                note = f" — _{t.next_step}_" if t.next_step else ""
                time_part = f" `{hhmm}`" if hhmm else ""
                lines.append(f"- [x] **[{tag}]** {t.title}{note}{time_part}")
                if t.description:
                    desc_one_line = " ".join(t.description.splitlines())
                    lines.append(f"  - Deskripsi: {desc_one_line}")
                if t.done_problem:
                    lines.append(f"  - Permasalahan: {' '.join(t.done_problem.splitlines())}")
                if t.done_solution:
                    lines.append(f"  - Solusi: {' '.join(t.done_solution.splitlines())}")
                if t.done_action:
                    lines.append(f"  - Action: {' '.join(t.done_action.splitlines())}")
                links = self.list_task_threads(t.id)
                if links:
                    refs = ", ".join(f"{lk.thread_title} (`{lk.thread_id}`)" for lk in links)
                    lines.append(f"  - Thread BB: {refs}")
                subs = self.list_subtasks(t.id)
                for st in subs:
                    mark = "x" if st.is_done else " "
                    lines.append(f"  - [{mark}] {st.title}")
            lines.append("")
        return "\n".join(lines).rstrip() + "\n"

    def get_active_task(self) -> Optional[Task]:
        row = self.conn.execute(
            "SELECT * FROM tasks WHERE bucket = 'today' ORDER BY position ASC, id ASC LIMIT 1"
        ).fetchone()
        return self._row_to_task(row) if row else None

    def update_task(
        self,
        task_id: int,
        title: Optional[str] = None,
        kind: Optional[str] = None,
        next_step: Optional[str] = None,
        due_time: Optional[str] = None,
        description: Optional[str] = None,
    ) -> Optional[Task]:
        fields: list[str] = []
        values: list[object] = []
        if title is not None and title.strip():
            fields.append("title = ?")
            values.append(title.strip())
        if description is not None:
            fields.append("description = ?")
            values.append(description.strip())
        if kind in ("support", "major"):
            fields.append("kind = ?")
            values.append(kind)
        if next_step is not None:
            fields.append("next_step = ?")
            values.append(next_step.strip())
        if due_time is not None:
            fields.append("due_time = ?")
            values.append(due_time.strip())
        if not fields:
            return self.get_task(task_id)
        values.append(task_id)
        self.conn.execute(
            f"UPDATE tasks SET {', '.join(fields)} WHERE id = ?", tuple(values)
        )
        self.conn.commit()
        return self.get_task(task_id)

    def update_done_notes(
        self,
        task_id: int,
        problem: str = "",
        solution: str = "",
        action: str = "",
    ) -> Optional[Task]:
        self.conn.execute(
            "UPDATE tasks SET done_problem = ?, done_solution = ?, done_action = ? WHERE id = ?",
            (problem.strip(), solution.strip(), action.strip(), task_id),
        )
        self.conn.commit()
        return self.get_task(task_id)

    def set_task_work_window(
        self, task_id: int, window_id: int, window_title: str
    ) -> None:
        self.conn.execute(
            "UPDATE tasks SET last_work_window_id = ?, last_work_window_title = ? WHERE id = ?",
            (window_id, window_title[:160], task_id),
        )
        self.conn.commit()

    def move_bucket(self, task_id: int, bucket: str, at_top: bool = False) -> None:
        if bucket not in ("today", "inbox"):
            return
        pos = self._min_position(bucket) if at_top else self._next_position(bucket)
        self.conn.execute(
            "UPDATE tasks SET bucket = ?, position = ?, completed_at = NULL WHERE id = ?",
            (bucket, pos, task_id),
        )
        self.conn.commit()

    def delete_task(self, task_id: int) -> None:
        self.conn.execute("DELETE FROM subtasks WHERE task_id = ?", (task_id,))
        self.conn.execute("DELETE FROM task_threads WHERE task_id = ?", (task_id,))
        self.conn.execute("DELETE FROM interrupt_stack WHERE task_id = ?", (task_id,))
        self.conn.execute("DELETE FROM tasks WHERE id = ?", (task_id,))
        self.conn.commit()

    # --- Subtasks (Checklist per Task) ---

    @staticmethod
    def _row_to_subtask(row: sqlite3.Row) -> Subtask:
        return Subtask(
            id=row["id"],
            task_id=row["task_id"],
            title=row["title"],
            is_done=bool(row["is_done"]),
            created_at=row["created_at"],
            completed_at=row["completed_at"],
        )

    def add_subtask(self, task_id: int, title: str) -> Subtask:
        clean = title.strip()
        if not clean:
            raise ValueError("Subtask title cannot be empty")
        cur = self.conn.execute(
            "INSERT INTO subtasks (task_id, title, is_done, created_at) VALUES (?, ?, 0, ?)",
            (task_id, clean, self._now()),
        )
        self.conn.commit()
        row = self.conn.execute(
            "SELECT * FROM subtasks WHERE id = ?", (int(cur.lastrowid),)
        ).fetchone()
        return self._row_to_subtask(row)

    def list_subtasks(self, task_id: int) -> list[Subtask]:
        rows = self.conn.execute(
            "SELECT * FROM subtasks WHERE task_id = ? ORDER BY is_done ASC, id ASC",
            (task_id,),
        ).fetchall()
        return [self._row_to_subtask(r) for r in rows]

    def toggle_subtask(self, subtask_id: int) -> Optional[Subtask]:
        row = self.conn.execute(
            "SELECT * FROM subtasks WHERE id = ?", (subtask_id,)
        ).fetchone()
        if row is None:
            return None
        new_done = 0 if row["is_done"] else 1
        done_at = self._now() if new_done else None
        self.conn.execute(
            "UPDATE subtasks SET is_done = ?, completed_at = ? WHERE id = ?",
            (new_done, done_at, subtask_id),
        )
        self.conn.commit()
        updated = self.conn.execute(
            "SELECT * FROM subtasks WHERE id = ?", (subtask_id,)
        ).fetchone()
        return self._row_to_subtask(updated) if updated else None

    def delete_subtask(self, subtask_id: int) -> None:
        self.conn.execute("DELETE FROM subtasks WHERE id = ?", (subtask_id,))
        self.conn.commit()

    # --- Linked BB Threads (1 Task <-> Many BB Threads) ---

    def link_thread(
        self, task_id: int, raw_thread_ref: str, thread_title: str = ""
    ) -> Optional[TaskThreadLink]:
        tid = extract_thread_id(raw_thread_ref)
        if not tid:
            return None
        clean_title = thread_title.strip() or tid
        self.conn.execute(
            """
            INSERT INTO task_threads (task_id, thread_id, thread_title, created_at)
            VALUES (?, ?, ?, ?)
            ON CONFLICT(task_id, thread_id) DO UPDATE SET
                thread_title = CASE
                    WHEN excluded.thread_title != '' AND excluded.thread_title != excluded.thread_id
                    THEN excluded.thread_title
                    ELSE task_threads.thread_title
                END
            """,
            (task_id, tid, clean_title, self._now()),
        )
        self.conn.commit()
        row = self.conn.execute(
            "SELECT * FROM task_threads WHERE task_id = ? AND thread_id = ?",
            (task_id, tid),
        ).fetchone()
        return (
            TaskThreadLink(
                id=row["id"],
                task_id=row["task_id"],
                thread_id=row["thread_id"],
                thread_title=row["thread_title"],
                created_at=row["created_at"],
            )
            if row
            else None
        )

    def unlink_thread(self, task_id: int, thread_id: str) -> None:
        self.conn.execute(
            "DELETE FROM task_threads WHERE task_id = ? AND thread_id = ?",
            (task_id, thread_id),
        )
        self.conn.commit()

    def list_task_threads(self, task_id: int) -> list[TaskThreadLink]:
        rows = self.conn.execute(
            "SELECT * FROM task_threads WHERE task_id = ? ORDER BY id ASC",
            (task_id,),
        ).fetchall()
        return [
            TaskThreadLink(
                id=r["id"],
                task_id=r["task_id"],
                thread_id=r["thread_id"],
                thread_title=r["thread_title"],
                created_at=r["created_at"],
            )
            for r in rows
        ]

    def find_task_for_thread(self, thread_id: str) -> Optional[Task]:
        row = self.conn.execute(
            """
            SELECT t.* FROM tasks t
            JOIN task_threads tt ON tt.task_id = t.id
            WHERE tt.thread_id = ?
            ORDER BY CASE t.bucket WHEN 'today' THEN 0 WHEN 'inbox' THEN 1 ELSE 2 END, t.id DESC
            LIMIT 1
            """,
            (thread_id,),
        ).fetchone()
        return self._row_to_task(row) if row else None

    def _normalize_positions(self, bucket: str = "today") -> None:
        tasks = self.list_tasks(bucket)
        for idx, t in enumerate(tasks):
            self.conn.execute(
                "UPDATE tasks SET position = ? WHERE id = ?", ((idx + 1) * 10, t.id)
            )
        self.conn.commit()

    def move_position(self, task_id: int, direction: int) -> None:
        """Move task up (direction < 0) or down (direction > 0) within 'today'."""
        tasks = self.list_tasks("today")
        idx = next((i for i, t in enumerate(tasks) if t.id == task_id), None)
        if idx is None:
            return
        target = idx + (-1 if direction < 0 else 1)
        if target < 0 or target >= len(tasks):
            return
        tasks[idx], tasks[target] = tasks[target], tasks[idx]
        for i, t in enumerate(tasks):
            self.conn.execute(
                "UPDATE tasks SET position = ? WHERE id = ?", ((i + 1) * 10, t.id)
            )
        self.conn.commit()

    def bring_to_top(self, task_id: int) -> None:
        pos = self._min_position("today")
        self.conn.execute(
            "UPDATE tasks SET bucket = 'today', position = ?, completed_at = NULL WHERE id = ?",
            (pos, task_id),
        )
        self.conn.commit()
        self._normalize_positions("today")

    def rotate_active_down(self, breadcrumb: str = "") -> Optional[Task]:
        """Pause #1 (optionally updating its breadcrumb) and swap #2 into #1."""
        tasks = self.list_tasks("today")
        if not tasks:
            return None
        current = tasks[0]
        if breadcrumb.strip():
            self.update_task(current.id, next_step=breadcrumb.strip())
        if len(tasks) < 2:
            return self.get_task(current.id)
        # Swap #1 and #2 so user moves cleanly to the next task without losing #1
        tasks[0], tasks[1] = tasks[1], tasks[0]
        for i, t in enumerate(tasks):
            self.conn.execute(
                "UPDATE tasks SET position = ? WHERE id = ?", ((i + 1) * 10, t.id)
            )
        self.conn.commit()
        return self.get_active_task()

    def sort_quick_wins_first(self) -> None:
        """Put support tasks (quick wins) before major tasks, keeping due_time tasks pinned first."""
        tasks = self.list_tasks("today")
        tasks.sort(
            key=lambda t: (
                0 if t.due_time else 1,
                t.due_time or "99:99",
                0 if t.kind == "support" else 1,
                t.position,
            )
        )
        for i, t in enumerate(tasks):
            self.conn.execute(
                "UPDATE tasks SET position = ? WHERE id = ?", ((i + 1) * 10, t.id)
            )
        self.conn.commit()

    # --- Interrupt / Context Stack ("Sela") ---

    def interrupt_with_new_task(
        self,
        title: str,
        kind: str = "support",
        next_step: str = "",
        due_time: str = "",
        description: str = "",
    ) -> tuple[Task, Optional[Task]]:
        """Push current #1 onto interrupt stack and place new urgent task at #1."""
        previous = self.get_active_task()
        if previous is not None:
            self.conn.execute(
                "INSERT INTO interrupt_stack (task_id, created_at) VALUES (?, ?)",
                (previous.id, self._now()),
            )
        new_task = self.add_task(
            title=title,
            kind=kind,
            next_step=next_step,
            bucket="today",
            due_time=due_time,
            at_top=True,
            description=description,
        )
        self._normalize_positions("today")
        return self.get_task(new_task.id) or new_task, previous

    def interrupt_stack_depth(self) -> int:
        row = self.conn.execute("SELECT COUNT(*) AS cnt FROM interrupt_stack").fetchone()
        return int(row["cnt"])

    def complete_task(self, task_id: int) -> tuple[Optional[Task], Optional[Task]]:
        """Mark task done; if an interrupted task is on the stack, automatically restore it to #1."""
        done_task = self.get_task(task_id)
        if done_task is None:
            return None, None
        self.conn.execute(
            "UPDATE tasks SET bucket = 'done', completed_at = ? WHERE id = ?",
            (self._now(), task_id),
        )
        self.conn.execute("DELETE FROM interrupt_stack WHERE task_id = ?", (task_id,))
        self.conn.commit()

        resumed: Optional[Task] = None
        while True:
            row = self.conn.execute(
                "SELECT id, task_id FROM interrupt_stack ORDER BY id DESC LIMIT 1"
            ).fetchone()
            if row is None:
                break
            self.conn.execute("DELETE FROM interrupt_stack WHERE id = ?", (row["id"],))
            self.conn.commit()
            candidate = self.get_task(int(row["task_id"]))
            if candidate and candidate.bucket != "done":
                self.bring_to_top(candidate.id)
                resumed = self.get_task(candidate.id)
                break

        return self.get_task(task_id), resumed

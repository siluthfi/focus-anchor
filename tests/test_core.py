"""Unit tests for Focus Anchor core storage and detour guard."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from focus_anchor.bb_monitor import BBStateTracker, BBThreadSummary
from focus_anchor.db import TaskStore
from focus_anchor.guard import DetourGuard, GuardConfig
from focus_anchor.pet import discover_pets
from focus_anchor.x11 import WindowInfo


class TestTaskStore(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.store = TaskStore(Path(self._tmp.name) / "test.db")

    def tearDown(self) -> None:
        self.store.close()
        self._tmp.cleanup()

    def test_queue_order_and_quick_wins_sort(self) -> None:
        m1 = self.store.add_task("Update plugin advanced", kind="major", next_step="Cek hook")
        s1 = self.store.add_task("Balas tiket SSL", kind="support")
        d1 = self.store.add_task("Health check server A", kind="major", due_time="14:00")

        self.assertEqual(self.store.get_active_task().id, m1.id)
        self.store.sort_quick_wins_first()
        ordered = [t.id for t in self.store.list_tasks("today")]
        # Due-time pinned first, then support quick-win, then major
        self.assertEqual(ordered, [d1.id, s1.id, m1.id])

    def test_sela_context_stack_restores_previous_task(self) -> None:
        major = self.store.add_task("Payment plugin", kind="major", next_step="Debug callback")
        self.store.set_task_work_window(major.id, 0x12345, "VS Code — payment")

        urgent, prev = self.store.interrupt_with_new_task("Support urgent OJS down", kind="support")
        self.assertEqual(prev.id, major.id)
        self.assertEqual(self.store.get_active_task().id, urgent.id)
        self.assertEqual(self.store.interrupt_stack_depth(), 1)

        done, resumed = self.store.complete_task(urgent.id)
        self.assertEqual(done.bucket, "done")
        self.assertIsNotNone(resumed)
        self.assertEqual(resumed.id, major.id)
        self.assertEqual(resumed.last_work_window_id, 0x12345)
        self.assertEqual(self.store.get_active_task().id, major.id)
        self.assertEqual(self.store.interrupt_stack_depth(), 0)

    def test_rotate_active_down_saves_breadcrumb(self) -> None:
        t1 = self.store.add_task("Task 1", kind="major")
        t2 = self.store.add_task("Task 2", kind="support")
        nxt = self.store.rotate_active_down("Sampai migration tabel X")
        self.assertEqual(nxt.id, t2.id)
        reloaded = self.store.get_task(t1.id)
        self.assertEqual(reloaded.next_step, "Sampai migration tabel X")

    def test_weekly_completed_markdown_report(self) -> None:
        t1 = self.store.add_task("Push health monitoring ke staging", kind="support")
        t2 = self.store.add_task("Update plugin advanced", kind="major", next_step="Rilis v2.1")
        self.store.complete_task(t1.id)
        self.store.complete_task(t2.id)
        md = self.store.format_completed_markdown(scope="week")
        self.assertIn("Total selesai: **2 task**", md)
        self.assertIn("Push health monitoring ke staging", md)
        self.assertIn("Update plugin advanced", md)
        self.assertIn("Rilis v2.1", md)

    def test_multi_thread_links_per_task_and_markdown_export(self) -> None:
        task = self.store.add_task("Health Monitoring update", kind="major")
        lk1 = self.store.link_thread(task.id, "@thread:thr_aaa111", "Health Monitoring v1")
        lk2 = self.store.link_thread(
            task.id,
            "https://example.getbb.app/threads/thr_bbb222",
            "Health Monitoring v2 (lanjut limit)",
        )
        self.assertIsNotNone(lk1)
        self.assertIsNotNone(lk2)
        links = self.store.list_task_threads(task.id)
        self.assertEqual([l.thread_id for l in links], ["thr_aaa111", "thr_bbb222"])
        found = self.store.find_task_for_thread("thr_bbb222")
        self.assertIsNotNone(found)
        self.assertEqual(found.id, task.id)

        self.store.complete_task(task.id)
        md = self.store.format_completed_markdown(scope="week")
        self.assertIn("thr_aaa111", md)
        self.assertIn("thr_bbb222", md)

        self.store.unlink_thread(task.id, "thr_aaa111")
        self.assertEqual([l.thread_id for l in self.store.list_task_threads(task.id)], ["thr_bbb222"])

    def test_subtasks_crud_and_markdown_export(self) -> None:
        task = self.store.add_task("OJT Plus Pop Up", kind="support")
        s1 = self.store.add_subtask(task.id, "Cek z-index modal")
        s2 = self.store.add_subtask(task.id, "Tes di tema Noble")
        self.assertEqual(len(self.store.list_subtasks(task.id)), 2)

        toggled = self.store.toggle_subtask(s1.id)
        self.assertIsNotNone(toggled)
        self.assertTrue(toggled.is_done)

        self.store.complete_task(task.id)
        md = self.store.format_completed_markdown(scope="week")
        self.assertIn("- [x] Cek z-index modal", md)
        self.assertIn("- [ ] Tes di tema Noble", md)

        self.store.delete_subtask(s2.id)
        self.assertEqual(len(self.store.list_subtasks(task.id)), 1)

    def test_task_description_create_update_and_export(self) -> None:
        t = self.store.add_task(
            "Kendala OTP Advanced Security",
            kind="major",
            description="Kena spam OTP lalu tidak muncul lagi di halaman login",
        )
        self.assertEqual(t.description, "Kena spam OTP lalu tidak muncul lagi di halaman login")
        updated = self.store.update_task(t.id, description="Sudah cek rate limit, lanjut patch UI")
        self.assertIsNotNone(updated)
        self.assertEqual(updated.description, "Sudah cek rate limit, lanjut patch UI")
        self.store.complete_task(t.id)
        md = self.store.format_completed_markdown(scope="week")
        self.assertIn("Deskripsi: Sudah cek rate limit, lanjut patch UI", md)

    def test_done_notes_problem_solution_action_and_export(self) -> None:
        t = self.store.add_task("Blazing cache error lagi", kind="support")
        done_t, _ = self.store.complete_task(t.id)
        self.assertIsNotNone(done_t)
        # Notes can be filled later after task is already marked done
        updated = self.store.update_done_notes(
            t.id,
            problem="File cache corrupt saat concurrent write",
            solution="Pakai atomic rename saat menulis cache",
            action="Patch plugin ojtBlazingCache v34 dan deploy staging",
        )
        self.assertIsNotNone(updated)
        self.assertEqual(updated.done_problem, "File cache corrupt saat concurrent write")
        md = self.store.format_completed_markdown(scope="week")
        self.assertIn("Permasalahan: File cache corrupt saat concurrent write", md)
        self.assertIn("Solusi: Pakai atomic rename saat menulis cache", md)
        self.assertIn("Action: Patch plugin ojtBlazingCache v34 dan deploy staging", md)

    def test_max_active_today_setting_default_and_update(self) -> None:
        self.assertEqual(self.store.get_int_setting("max_active_today", 3), 3)
        self.store.set_setting("max_active_today", "2")
        self.assertEqual(self.store.get_int_setting("max_active_today", 3), 2)


class TestDetourGuard(unittest.TestCase):
    def setUp(self) -> None:
        self.guard = DetourGuard(
            GuardConfig(
                enabled=True,
                chat_detour_seconds=120,
                entertainment_detour_seconds=20,
            )
        )
        self.work_win = WindowInfo(0x100, "code Code", "app.py - Visual Studio Code")
        self.wa_win = WindowInfo(0x200, "google-chrome", "WhatsApp — Google Chrome")
        self.yt_win = WindowInfo(0x300, "google-chrome", "YouTube — Google Chrome")

    def test_chat_detour_allows_2_minutes_then_triggers_and_snoozes(self) -> None:
        r0 = self.guard.tick(10.0, self.work_win, set(), focus_session_active=True)
        self.assertEqual(r0.state, "work")
        self.assertEqual(self.guard.last_work_window.window_id, 0x100)

        r1 = self.guard.tick(11.0, self.wa_win, set(), focus_session_active=True)
        self.assertEqual(r1.state, "detour")
        self.assertEqual(r1.category, "chat")
        self.assertEqual(r1.remaining_seconds, 120)

        r2 = self.guard.tick(131.0, self.wa_win, set(), focus_session_active=True)
        self.assertEqual(r2.state, "trigger_overlay")
        self.assertEqual(r2.category, "chat")

        self.guard.snooze(132.0, 120)
        r3 = self.guard.tick(200.0, self.wa_win, set(), focus_session_active=True)
        self.assertEqual(r3.state, "snoozed")

    def test_entertainment_triggers_in_20_seconds(self) -> None:
        self.guard.tick(0.0, self.work_win, set(), focus_session_active=True)
        r1 = self.guard.tick(1.0, self.yt_win, set(), focus_session_active=True)
        self.assertEqual(r1.state, "detour")
        self.assertEqual(r1.category, "entertainment")

        r2 = self.guard.tick(21.0, self.yt_win, set(), focus_session_active=True)
        self.assertEqual(r2.state, "trigger_overlay")
        self.assertEqual(r2.category, "entertainment")

    def test_returning_to_work_resets_detour(self) -> None:
        self.guard.tick(0.0, self.work_win, set(), focus_session_active=True)
        self.guard.tick(1.0, self.yt_win, set(), focus_session_active=True)
        r_back = self.guard.tick(10.0, self.work_win, set(), focus_session_active=True)
        self.assertEqual(r_back.state, "work")
        r_again = self.guard.tick(15.0, self.yt_win, set(), focus_session_active=True)
        self.assertEqual(r_again.state, "detour")
        self.assertEqual(r_again.remaining_seconds, 20)


class TestBBMonitorAndPets(unittest.TestCase):
    def test_bb_state_tracker_detects_finished_and_errored_transitions(self) -> None:
        tracker = BBStateTracker()
        t1 = BBThreadSummary("thr_1", "Advance Security 3.4", "active")
        t2 = BBThreadSummary("thr_2", "Health Check", "active")
        t3 = BBThreadSummary("thr_3", "Old Thread", "idle")

        # Initial snapshot establishes baseline (does not fire false "finished" alerts)
        s0 = tracker.update([t1, t2, t3])
        self.assertEqual(len(s0.active), 2)
        self.assertEqual(len(s0.newly_finished), 0)

        # Next snapshot: t1 finishes, t2 errors
        s1 = tracker.update(
            [
                BBThreadSummary("thr_1", "Advance Security 3.4", "idle"),
                BBThreadSummary("thr_2", "Health Check", "error"),
                t3,
            ]
        )
        self.assertEqual(len(s1.active), 0)
        self.assertEqual([t.id for t in s1.newly_finished], ["thr_1"])
        self.assertEqual([t.id for t in s1.newly_errored], ["thr_2"])
        self.assertEqual([t.id for t in s1.recent_finished], ["thr_1"])

    def test_discover_local_codex_pets(self) -> None:
        from focus_anchor.pet import SpriteSheetFrames

        pets = discover_pets()
        self.assertGreaterEqual(len(pets), 1)
        for p in pets:
            self.assertTrue(p.spritesheet_path.is_file())
            sf = SpriteSheetFrames(p.spritesheet_path, sprite_version=p.sprite_version)
            # Both v1 (8x9 = 1872px) and v2 (8x11 = 2288px) must slice to 192x208 cells
            self.assertEqual(sf.cell_width, 192)
            self.assertEqual(sf.cell_height, 208)
            self.assertGreaterEqual(len(sf.get_frames("idle")), 1)


if __name__ == "__main__":
    unittest.main()

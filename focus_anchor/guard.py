"""Pure detour-guard state machine for chat (2m allowance) vs entertainment (20s interrupt)."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Optional

from .x11 import WindowInfo


@dataclass(frozen=True)
class GuardConfig:
    enabled: bool = True
    chat_detour_seconds: int = 120
    entertainment_detour_seconds: int = 20
    chat_keywords: tuple[str, ...] = ("discord", "whatsapp", "web.whatsapp", "telegram", "slack")
    entertainment_keywords: tuple[str, ...] = (
        "youtube",
        "tiktok",
        "instagram",
        "twitter",
        "x.com",
        "reddit",
        "facebook",
        "netflix",
        "twitch",
        "shorts",
    )


@dataclass(frozen=True)
class GuardTickResult:
    state: str  # "idle" | "work" | "detour" | "snoozed" | "trigger_overlay"
    category: str = ""  # "" | "chat" | "entertainment"
    remaining_seconds: int = 0
    elapsed_seconds: int = 0
    matched_keyword: str = ""
    window: Optional[WindowInfo] = None
    work_window_changed: bool = False


class DetourGuard:
    def __init__(self, config: Optional[GuardConfig] = None) -> None:
        self.config = config or GuardConfig()
        self.last_work_window: Optional[WindowInfo] = None
        self._detour_category: str = ""
        self._detour_started_at: Optional[float] = None
        self._snooze_until: float = 0.0
        self._overlay_triggered: bool = False

    def update_config(self, config: GuardConfig) -> None:
        self.config = config

    def classify(self, window: WindowInfo) -> tuple[str, str]:
        text = window.searchable_text
        # Entertainment checked first so e.g. a YouTube link inside browser isn't treated as work
        for kw in self.config.entertainment_keywords:
            if kw and kw in text:
                return "entertainment", kw
        for kw in self.config.chat_keywords:
            if kw and kw in text:
                return "chat", kw
        return "work", ""

    def snooze(self, now: float, seconds: int = 120) -> None:
        self._snooze_until = now + max(5, seconds)
        self._overlay_triggered = False

    def reset_detour(self) -> None:
        self._detour_category = ""
        self._detour_started_at = None
        self._snooze_until = 0.0
        self._overlay_triggered = False

    def tick(
        self,
        now: float,
        active_window: Optional[WindowInfo],
        own_window_ids: set[int],
        focus_session_active: bool,
    ) -> GuardTickResult:
        if active_window is None or active_window.window_id in own_window_ids:
            return GuardTickResult(state="idle")

        category, matched = self.classify(active_window)

        if category == "work":
            changed = (
                self.last_work_window is None
                or self.last_work_window.window_id != active_window.window_id
            )
            self.last_work_window = active_window
            self.reset_detour()
            return GuardTickResult(
                state="work",
                window=active_window,
                work_window_changed=changed,
            )

        # In a chat or entertainment window
        if not self.config.enabled or not focus_session_active:
            self.reset_detour()
            return GuardTickResult(state="idle", category=category, matched_keyword=matched, window=active_window)

        if now < self._snooze_until:
            rem = int(max(0, round(self._snooze_until - now)))
            return GuardTickResult(
                state="snoozed",
                category=category,
                remaining_seconds=rem,
                matched_keyword=matched,
                window=active_window,
            )

        if self._detour_category != category or self._detour_started_at is None:
            self._detour_category = category
            self._detour_started_at = now
            self._overlay_triggered = False

        limit = (
            self.config.chat_detour_seconds
            if category == "chat"
            else self.config.entertainment_detour_seconds
        )
        elapsed = int(max(0, now - self._detour_started_at))
        remaining = max(0, limit - elapsed)

        if elapsed >= limit and not self._overlay_triggered:
            self._overlay_triggered = True
            return GuardTickResult(
                state="trigger_overlay",
                category=category,
                remaining_seconds=0,
                elapsed_seconds=elapsed,
                matched_keyword=matched,
                window=active_window,
            )

        return GuardTickResult(
            state="detour",
            category=category,
            remaining_seconds=remaining,
            elapsed_seconds=elapsed,
            matched_keyword=matched,
            window=active_window,
        )

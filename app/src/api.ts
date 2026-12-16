// Bridge to the Rust backend. In a plain browser (vite dev / screenshots) every call goes to
// an in-memory mock so the UI can be previewed without the desktop shell.

import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen, type UnlistenFn } from "@tauri-apps/api/event";
import { currentMonitor, getCurrentWindow, LogicalPosition, LogicalSize } from "@tauri-apps/api/window";

export const IN_TAURI = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export type Task = {
  id: number;
  title: string;
  description: string;
  kind: "support" | "major" | string;
  next_step: string;
  bucket: string;
  position: number;
  due_time: string;
  scheduled_date: string;
  last_work_window_id: number | null;
  last_work_window_title: string;
  created_at: string;
  completed_at: string | null;
  done_problem: string;
  done_solution: string;
  done_action: string;
};
export type Subtask = { id: number; task_id: number; title: string; is_done: boolean };
export type Link = { id: number; task_id: number; thread_id: string; thread_title: string };
export type TaskCard = Task & { subtasks: Subtask[]; links: Link[] };
export type HudView = {
  progress_task: Task|null;
  task: Task | null;
  depth: number;
  subtasks: Subtask[];
  links: Link[];
  timer: string;
  focus_timer: string;
  guard_status: string;
  tone: "running" | "paused" | "chat" | "fun";
  progress: number;
  banner: string;
  focus_running: boolean;
  companion_mode: string;
  pet_animation: string;
  can_return: boolean;
  compact: boolean;
  pet_visible: boolean;
};
export type QueueView = { today: TaskCard[]; inbox: TaskCard[]; max_active: number; done_today: number };
export type DoneView = { groups: { day: string; tasks: TaskCard[] }[]; count: number };
export type BBThread = { id: string; title: string; status: string; updated_at: string };
export type PetCard = {
  key: string;
  kind: "running" | "done" | "error" | "info";
  title: string;
  subtitle: string;
  dismissible: boolean;
  opens_bb: boolean;
  thread_id: string | null;
};
export type Boot = { view: string; params: Record<string, string> };

/** Which view this window shows. Tauri injects `window.__FA__`; the browser uses `#view?a=b`. */
export function bootInfo(): Boot {
  const injected = (window as unknown as { __FA__?: Boot }).__FA__;
  if (injected) return injected;
  const [view, query] = location.hash.replace(/^#\/?/, "").split("?");
  return { view: view || "hud", params: Object.fromEntries(new URLSearchParams(query ?? "")) };
}

export async function call<T = void>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (IN_TAURI) return tauriInvoke<T>(cmd, args);
  const mock = await import("./mock");
  return mock.invoke(cmd, args) as Promise<T>;
}

export async function on<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  if (IN_TAURI) return tauriListen<T>(event, (e) => handler(e.payload));
  const mock = await import("./mock");
  return mock.listen(event, handler as (p: unknown) => void);
}

// ---------------------------------------------------------------- window helpers (no-ops in a browser)

export const win = {
  async size(width: number, height: number) {
    if (IN_TAURI) await getCurrentWindow().setSize(new LogicalSize(Math.ceil(width), Math.ceil(height)));
  },
  /** Resize but keep the bottom edge where it is (the pet grows upwards). */
  async sizeFromBottom(width: number, height: number) {
    if (!IN_TAURI) return;
    const w = getCurrentWindow();
    const scale = await w.scaleFactor();
    const pos = (await w.outerPosition()).toLogical(scale);
    const old = (await w.outerSize()).toLogical(scale);
    const right = pos.x + old.width;
    const bottom = pos.y + old.height;
    await w.setSize(new LogicalSize(Math.ceil(width), Math.ceil(height)));
    await w.setPosition(new LogicalPosition(Math.round(right - width), Math.round(bottom - height)));
  },
  /** Pull a floating window back inside its monitor (e.g. after it grew wider). */
  async keepOnScreen() {
    if (!IN_TAURI) return;
    const w = getCurrentWindow();
    const mon = await currentMonitor();
    if (!mon) return;
    const scale = mon.scaleFactor;
    const area = mon.workArea ?? { position: mon.position, size: mon.size };
    const left = area.position.x / scale;
    const top = area.position.y / scale;
    const right = left + area.size.width / scale;
    const bottom = top + area.size.height / scale;
    const pos = (await w.outerPosition()).toLogical(scale);
    const size = (await w.outerSize()).toLogical(scale);
    const x = Math.min(Math.max(pos.x, left), right - size.width);
    const y = Math.min(Math.max(pos.y, top), bottom - size.height);
    if (Math.round(x) !== Math.round(pos.x) || Math.round(y) !== Math.round(pos.y))
      await w.setPosition(new LogicalPosition(Math.round(x), Math.round(y)));
  },
  async show(focus = true) {
    if (!IN_TAURI) return;
    const w = getCurrentWindow();
    await w.show();
    if (focus) await w.setFocus();
  },
  async center() {
    if (IN_TAURI) await getCurrentWindow().center();
  },
  async close() {
    if (IN_TAURI) await getCurrentWindow().close();
    else document.body.dataset.closed = "1";
  },
  async onMove(handler:(position:{x:number;y:number})=>void):Promise<UnlistenFn> {
    if(!IN_TAURI)return ()=>{};
    return getCurrentWindow().onMoved(event=>handler(event.payload));
  },
  async drag() {
    if (IN_TAURI) await getCurrentWindow().startDragging();
  },
  async hide() {
    if (IN_TAURI) await getCurrentWindow().hide();
  },
};

/** Native popup menu (Tauri) — in the browser, picks nothing. */
export type MenuEntry = { text: string; action?: () => void; checked?: boolean } | "-";
export async function popupMenu(entries: MenuEntry[]) {
  if (!IN_TAURI) return;
  const { Menu, MenuItem, PredefinedMenuItem, CheckMenuItem } = await import("@tauri-apps/api/menu");
  const items = await Promise.all(
    entries.map((e) => {
      if (e === "-") return PredefinedMenuItem.new({ item: "Separator" });
      if (e.checked !== undefined)
        return CheckMenuItem.new({ text: e.text, checked: e.checked, action: () => e.action?.() });
      return MenuItem.new({ text: e.text, action: () => e.action?.() });
    }),
  );
  const menu = await Menu.new({ items });
  await menu.popup();
}

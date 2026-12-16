import { Show, createSignal, onMount } from "solid-js";
import { call, on, popupMenu, win, type HudView } from "../api";
import { t } from "../i18n";
import { Btn, Icon, TimeLine, useFitWindow } from "../ui";

const TIMER_COLOR: Record<string, string> = {
  running: "var(--accent)",
  paused: "var(--faint)",
  chat: "var(--warn)",
  fun: "var(--danger)",
};

export const HUD_WIDTH = 404;

export default function Hud() {
  const [v, setV] = createSignal<HudView | null>(null);
  let panel: HTMLDivElement | undefined;

  onMount(async () => {
    setV(await call<HudView>("hud_view"));
    void on<HudView>("fa://hud", setV);
  });
  useFitWindow(() => panel, { focus: false, clamp: true });

  const open = (kind: string, params: Record<string, string> = {}) => call("open_window", { kind, params });
  const task = () => v()?.task ?? null;
  const subs = () => v()?.subtasks ?? [];
  const openSubs = () => subs().filter((s) => !s.is_done);
  const doneCount = () => subs().length - openSubs().length;

  const step = (): { text: string; icon: string } | null => {
    const tk = task();
    if (!tk) return null;
    if (tk.next_step) return { text: tk.next_step, icon: "arrow-right" };
    if (openSubs().length) return { text: `${openSubs()[0].title}   ${doneCount()}/${subs().length}`, icon: "square" };
    if (tk.kind === "major") return { text: t("hud.step_prompt"), icon: "pencil" };
    return null;
  };

  // Drag after 4px of movement, so a double-click (collapse) still lands.
  let press: { x: number; y: number } | null = null;
  const onDown = (e: PointerEvent) => {
    if (e.button !== 0 || (e.target as HTMLElement).closest("button")) return;
    press = { x: e.screenX, y: e.screenY };
  };
  const onMove = (e: PointerEvent) => {
    if (!press || !(e.buttons & 1)) return;
    if (Math.abs(e.screenX - press.x) + Math.abs(e.screenY - press.y) >= 4) {
      press = null;
      void win.drag();
    }
  };

  const subtasksClick = async () => {
    const tk = task();
    if (!tk) return;
    if (!subs().length) return open("subtasks", { task_id: String(tk.id) });
    await popupMenu([
      ...subs().map((s) => ({
        text: s.title.slice(0, 52),
        checked: s.is_done,
        action: () => void call("toggle_subtask", { id: s.id }),
      })),
      "-",
      { text: t("hud.add_subtask"), action: () => void open("subtasks", { task_id: String(tk.id) }) },
    ]);
  };

  const threadsClick = async () => {
    const tk = task();
    if (!tk) return;
    const links = v()?.links ?? [];
    if (!links.length) return open("threads", { task_id: String(tk.id) });
    if (links.length === 1) return call("open_bb", { thread_id: links[0].thread_id });
    await popupMenu([
      ...links.map((l) => ({ text: l.thread_title.slice(0, 52), action: () => void call("open_bb", { thread_id: l.thread_id }) })),
      "-",
      { text: t("hud.add_thread"), action: () => void open("threads", { task_id: String(tk.id) }) },
    ]);
  };

  return (
    <div
      ref={panel}
      class={`panel hud tone-${v()?.tone ?? "paused"}`}
      style={{ "min-width": `${HUD_WIDTH}px`, width: "max-content", "max-width": "560px", padding: "12px 16px", display: "flex", "flex-direction": "column", gap: "8px" }}
      onPointerDown={onDown}
      onPointerMove={onMove}
      onPointerUp={() => (press = null)}
      onDblClick={(e) => {
        if (!(e.target as HTMLElement).closest("button")) void call("toggle_compact");
      }}
    >
      {/* width 0 / min-width 100%: text never widens the HUD; the action row sets its width */}
      <div class="col" style={{ width: "0", "min-width": "100%", gap: "8px" }}>
      <div class="row">
        <Show when={task()}>
          <span class="rank on">#1</span>
        </Show>
        <span class="task-title ellipsis grow" title={task() ? `${task()!.title}${task()!.description ? `\n\n${task()!.description}` : ""}` : t("hud.empty_hint")}>
          {task() ? `${task()!.due_time ? `[${task()!.due_time}] ` : ""}${task()!.title}` : t("hud.empty_title")}
        </span>
        <Show when={(v()?.depth ?? 0) > 0}>
          <span class="meta stack">{t("hud.parked", { n: v()!.depth })}</span>
        </Show>
<Show when={v()?.companion_mode!=="tasks"}>        <span
          class="mono"
          title={t("hud.collapse_tip")}
          style={{ "font-size": "16px", "font-weight": 500, color: TIMER_COLOR[v()?.tone ?? "paused"], "padding-left": "8px", "white-space": "nowrap" }}
        >
          {v()?.timer ?? "25:00"}
        </span></Show>
      </div>

      <Show when={!v()?.compact}>
        <Show when={step()}>
          <Btn variant="link" title={task()?.next_step || undefined} onClick={() => void open("step")}>
            <Icon name={step()!.icon} color="var(--faint)" />
            <span class="ellipsis">{step()!.text}</span>
          </Btn>
        </Show>
        <Show when={v()?.banner}>
          <div class="status wrap">{v()!.banner}</div>
        </Show>
        <Show when={v()?.companion_mode!=="tasks"}><TimeLine progress={v()?.progress ?? 0} tone={v()?.tone ?? "paused"} /></Show>
      </Show>
      </div>

      <Show when={!v()?.compact}>
        <div class="row tight" style={{ "padding-top": "4px" }}>
<Show when={v()?.companion_mode!=="tasks"}>          <Btn
            variant="primary"
            icon={v()?.focus_running ? "pause" : "play"}
            label={v()?.focus_running ? t("hud.pause") : t("hud.start")}
            onClick={() => void call("toggle_focus")}
          />
</Show>          <Btn icon="check" tone="done" label={t("hud.done")} disabled={!task()} onClick={() => void call("complete_active")} />
<Show when={v()?.companion_mode!=="tasks"}>          <Btn icon="zap" tone="warn" label={t("hud.sela")} title={t("hud.sela_tip")} disabled={!task()} onClick={() => void open("capture", { sela: "1" })} />
          <Btn variant="icon" icon="undo" title={t("hud.return_tip")} disabled={!v()?.can_return} onClick={() => void call("return_to_work")} />
</Show>          <span class="spacer" />
          <Show when={task()}>
            <Btn variant="icon" icon="link" title={t("hud.threads_tip")} count={v()?.links.length ? String(v()!.links.length) : undefined} onClick={() => void threadsClick()} />
            <Btn variant="icon" icon="list-checks" title={t("hud.subtasks_tip")} count={subs().length ? `${doneCount()}/${subs().length}` : undefined} onClick={() => void subtasksClick()} />
          </Show>
          <Btn variant="icon" icon="list" title={t("hud.queue_tip")} onClick={() => void open("queue")} />
          <Btn variant="icon" icon="plus" title={t("hud.add_tip")} onClick={() => void open("capture")} />
          <Btn variant="icon" icon="smile" title={t("hud.pet_tip")} onClick={() => void call("toggle_pet")} />
        </div>
      </Show>
    </div>
  );
}

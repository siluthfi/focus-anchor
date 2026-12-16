import { Show, createResource } from "solid-js";
import { call, type Task } from "../api";
import { t } from "../i18n";
import { Btn, Icon, StepLine, useEscape, useFitWindow } from "../ui";

const APP_NAMES: Record<string, string> = {
  youtube: "YouTube",
  tiktok: "TikTok",
  "x.com": "X",
  whatsapp: "WhatsApp",
  "web.whatsapp": "WhatsApp",
};

/** Soft interrupt after a detour runs past its allowance. Esc = +2 minutes. */
export default function Overlay(props: { params: Record<string, string> }) {
  const category = props.params.category ?? "entertainment";
  const keyword = (props.params.keyword ?? "").toLowerCase();
  const elapsed = Number(props.params.elapsed ?? "0");
  const [task] = createResource(() => call<Task | null>("active_task"));
  let panel: HTMLDivElement | undefined;
  useFitWindow(() => panel, { width: 496, center: true });

  const accent = category === "chat" ? "var(--warn)" : "var(--danger)";
  const app = keyword
    ? APP_NAMES[keyword] ?? keyword.charAt(0).toUpperCase() + keyword.slice(1)
    : category === "chat"
      ? t("hud.detour_chat")
      : t("hud.detour_fun");
  const heading =
    category === "chat" ? t("overlay.chat_title", { mins: Math.max(1, Math.round(elapsed / 60)), app }) : t("overlay.fun_title", { app });
  const sub = category === "chat" ? t("overlay.chat_sub") : t("overlay.fun_sub");
  const act = (action: string) => call("overlay_action", { action });
  useEscape(() => void act("snooze"));

  return (
    <div ref={panel} class="panel" style={{ width: "496px", padding: "24px", display: "flex", "flex-direction": "column", gap: "8px", "border-color": accent }}>
      <div class="row top" style={{ gap: "12px" }}>
        <Icon name="alert" color={accent} size={20} />
        <span class="title wrap grow">{heading}</span>
      </div>
      <span class="muted wrap" style={{ "padding-left": "32px" }}>{sub}</span>
      <div class="notes" style={{ display: "flex", "flex-direction": "column", gap: "4px", margin: "8px 0", padding: "12px" }}>
        <span class="task-title">{task() ? t("overlay.task", { title: task()!.title }) : t("overlay.no_task")}</span>
        <Show when={task()?.next_step}>
          <StepLine text={task()!.next_step} />
        </Show>
      </div>
      <div class="row">
        <Btn variant="primary" wide icon="undo" label={t("overlay.back")} onClick={() => void act("back")} />
        <Btn icon="clock" label={t("overlay.snooze")} onClick={() => void act("snooze")} />
        <Btn icon="plus" tone="warn" label={t("overlay.capture")} onClick={() => void act("capture")} />
      </div>
    </div>
  );
}

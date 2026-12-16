import { For, Show, createMemo, createResource, createSignal, onMount, type JSX } from "solid-js";
import { call, on, win, type BBThread, type Link, type Subtask, type TaskCard } from "../api";
import { t } from "../i18n";
import { Btn, Icon, useEscape, useFitWindow } from "../ui";

// ------------------------------------------------------------------------------ shared fragments

export function SubtaskList(props: { items: Subtask[] }) {
  return (
    <div class="col" style={{ gap: "0" }}>
      <For each={props.items}>
        {(s) => (
          <div class="row tight">
            <label class={`check grow ${s.is_done ? "done" : ""}`} style={{ padding: "4px 0" }}>
              <input type="checkbox" checked={s.is_done} onChange={() => void call("toggle_subtask", { id: s.id })} />
              <span class="wrap">{s.title}</span>
            </label>
            <Btn variant="icon" icon="x" title={t("subtasks.remove")} onClick={() => void call("delete_subtask", { id: s.id })} />
          </div>
        )}
      </For>
    </div>
  );
}

export function ThreadChips(props: { taskId: number; links: Link[]; unlink?: boolean }) {
  return (
    <div class="col" style={{ gap: "4px" }}>
      <For each={props.links}>
        {(l) => (
          <div class="row tight">
            <Btn
              variant="chip"
              icon="link"
              label={l.thread_title.slice(0, 60)}
              title={t("threads.open_tip", { id: l.thread_id })}
              onClick={() => void call("open_bb", { thread_id: l.thread_id })}
            />
            <Show when={props.unlink !== false}>
              <Btn
                variant="icon"
                icon="x"
                title={t("threads.unlink_tip")}
                onClick={() => void call("unlink_thread", { task_id: props.taskId, thread_id: l.thread_id })}
              />
            </Show>
          </div>
        )}
      </For>
    </div>
  );
}

/** Fixed-height dialog with a scrolling body. */
function ListDialog(props: { width: number; height: number; title: string; heading: string; top: JSX.Element; body: JSX.Element }) {
  let panel: HTMLDivElement | undefined;
  useFitWindow(() => panel, { width: props.width, center: true });
  useEscape(() => void win.close());
  return (
    <div ref={panel} class="panel dialog" style={{ width: `${props.width}px`, height: `${props.height}px` }}>
      <div class="dialog-head">
        <span class="title ellipsis">{props.title}</span>
        <span class="muted ellipsis">{props.heading}</span>
      </div>
      {props.top}
      <div class="scroll grow">{props.body}</div>
      <div class="dialog-foot">
        <span class="spacer" />
        <Btn variant="primary" label={t("common.done")} onClick={() => void win.close()} />
      </div>
    </div>
  );
}

function useTask(id: number) {
  const [task, { refetch }] = createResource(() => call<TaskCard | null>("get_task", { id }));
  onMount(() => void on("fa://changed", () => void refetch()));
  return task;
}

// ------------------------------------------------------------------------------ subtasks

export function Subtasks(props: { params: Record<string, string> }) {
  const id = Number(props.params.task_id);
  const task = useTask(id);
  const [text, setText] = createSignal("");
  let input: HTMLInputElement | undefined;
  const add = async () => {
    if (!text().trim()) return;
    await call("add_subtask", { task_id: id, title: text().trim() });
    setText("");
    input?.focus();
  };
  onMount(() => setTimeout(() => input?.focus(), 40));
  const title = () => task()?.title ?? "";
  return (
    <ListDialog
      width={480}
      height={380}
      title={t("subtasks.title", { title: title().slice(0, 36) })}
      heading={t("subtasks.heading", { title: title() })}
      top={
        <div class="row">
          <input
            ref={input}
            class="input grow"
            placeholder={t("subtasks.placeholder")}
            value={text()}
            onInput={(e) => setText(e.currentTarget.value)}
            onKeyDown={(e) => e.key === "Enter" && void add()}
          />
          <Btn variant="primary" icon="plus" label={t("common.add")} onClick={() => void add()} />
        </div>
      }
      body={
        <Show when={task()?.subtasks.length} fallback={<span class="muted">{t("subtasks.empty")}</span>}>
          <SubtaskList items={task()!.subtasks} />
        </Show>
      }
    />
  );
}

// ------------------------------------------------------------------------------ link BB threads

const STATUS_ICON: Record<string, [string, string]> = {
  active: ["loader", "var(--accent)"],
  error: ["alert", "var(--danger)"],
};

export function Threads(props: { params: Record<string, string> }) {
  const id = Number(props.params.task_id);
  const task = useTask(id);
  const [threads, { refetch }] = createResource(() => call<BBThread[]>("bb_threads"));
  onMount(() => void on("fa://bb", () => void refetch()));
  const [ref, setRef] = createSignal("");
  const [query, setQuery] = createSignal("");
  const [status, setStatus] = createSignal<{ text: string; ok: boolean } | null>(null);
  let input: HTMLInputElement | undefined;
  onMount(() => setTimeout(() => input?.focus(), 40));

  const linked = createMemo(() => new Set((task()?.links ?? []).map((l) => l.thread_id)));
  const candidates = createMemo(() => {
    const q = query().trim().toLowerCase();
    return (threads() ?? []).filter((th) => !q || th.title.toLowerCase().includes(q) || th.id.toLowerCase().includes(q)).slice(0, 80);
  });

  const paste = async () => {
    const res = await call<{ status: string; title: string; id: string }>("link_thread", { task_id: id, raw: ref().trim(), title: null });
    if (res.status === "bad") return setStatus({ text: t("threads.bad_format"), ok: false });
    setRef("");
    setStatus({
      text: res.status === "fetching" ? t("threads.linked_fetching", { id: res.id }) : t("threads.linked", { title: res.title.slice(0, 40) }),
      ok: true,
    });
  };
  const pick = async (th: BBThread) => {
    if (linked().has(th.id)) return call("unlink_thread", { task_id: id, thread_id: th.id });
    await call("link_thread", { task_id: id, raw: th.id, title: th.title });
    setStatus({ text: t("threads.linked", { title: th.title.slice(0, 40) }), ok: true });
  };
  const title = () => task()?.title ?? "";

  return (
    <ListDialog
      width={540}
      height={500}
      title={t("threads.title", { title: title().slice(0, 36) })}
      heading={t("threads.heading", { title: title() })}
      top={
        <>
          <div class="row">
            <input
              ref={input}
              class="input grow"
              placeholder={t("threads.paste_placeholder")}
              value={ref()}
              onInput={(e) => setRef(e.currentTarget.value)}
              onKeyDown={(e) => e.key === "Enter" && void paste()}
            />
            <Btn variant="primary" icon="link" label={t("threads.paste")} onClick={() => void paste()} />
          </div>
          <Show when={status()}>
            <span class={status()!.ok ? "status" : "error"}>{status()!.text}</span>
          </Show>
          <span class="muted">{t("threads.or_pick")}</span>
          <div class="row" style={{ position: "relative" }}>
            <span style={{ position: "absolute", left: "8px", top: "7px" }}>
              <Icon name="search" color="var(--faint)" />
            </span>
            <input class="input" style={{ "padding-left": "30px" }} placeholder={t("threads.search")} value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
          </div>
        </>
      }
      body={
        <div class="col" style={{ gap: "4px" }}>
          <Show when={candidates().length} fallback={<span class="muted">{query().trim() ? t("threads.no_match", { q: query().trim() }) : t("threads.unavailable")}</span>}>
            <For each={candidates()}>
              {(th) => {
                const [icon, color] = STATUS_ICON[th.status] ?? ["check", "var(--done)"];
                return (
                  <div class="card" style={{ padding: "8px 8px 8px 12px", "flex-direction": "row", "align-items": "center" }}>
                    <Icon name={icon} color={color} />
                    <span class="ellipsis grow" title={`${th.title}\n${th.id}`}>{th.title}</span>
                    <Show when={linked().has(th.id)} fallback={<Btn variant="primary" icon="plus" label={t("threads.pick")} onClick={() => void pick(th)} />}>
                      <Btn variant="ghost" icon="check" label={t("threads.is_linked")} onClick={() => void pick(th)} />
                    </Show>
                  </div>
                );
              }}
            </For>
          </Show>
        </div>
      }
    />
  );
}

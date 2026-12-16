import { For, Match, Show, Switch, createResource, createSignal, onMount, type JSX } from "solid-js";
import { call, on, popupMenu, win, type DoneView, type HudView, type QueueView, type TaskCard } from "../api";
import { t } from "../i18n";
import { Btn, KindPicker, StepLine, TimeLine, useEscape, useNavigationShortcuts } from "../ui";
import { SubtaskList, ThreadChips } from "./Lists";
import Settings from "./Settings";
import Calendar from "./Calendar";
import Activity from "./Activity";

const TABS = ["today", "inbox", "done", "activity", "calendar", "settings"] as const;
type Tab = (typeof TABS)[number];

export default function Queue(props: { params: Record<string, string> }) {
  const [tab, setTab] = createSignal<Tab>((TABS as readonly string[]).includes(props.params.tab) ? (props.params.tab as Tab) : "today");
  const [scope, setScope] = createSignal("week");
  const [queue, { refetch: refetchQueue }] = createResource(() => call<QueueView>("queue_view"));
  const [done, { refetch: refetchDone }] = createResource(scope, (s) => call<DoneView>("done_view", { scope: s }));
  const [hud, setHud] = createSignal<HudView | null>(null);
  const [title, setTitle] = createSignal("");
  const [kind, setKind] = createSignal("support");
  const [doneStatus, setDoneStatus] = createSignal("");
  const [confirm, setConfirm] = createSignal<number | null>(null);

  onMount(async () => {
    void on("fa://changed", () => {
      void refetchQueue();
      void refetchDone();
    });
    void on<HudView>("fa://hud", setHud);
    void on<Record<string, string>>("fa://params", (p) => p.tab && setTab(p.tab as Tab));
    setHud(await call<HudView>("hud_view"));
    await win.show();
  });
  useEscape(() => void win.close());
  useNavigationShortcuts({capture:()=>void call("open_window",{kind:"capture",params:{}}),tasks:()=>setTab("today"),activity:()=>setTab("activity"),calendar:()=>setTab("calendar"),settings:()=>setTab("settings")});

  const quickAdd = async () => {
    if (!title().trim()) return;
    await call("quick_add", { title: title().trim(), kind: kind() });
    setTitle("");
  };
  const op = (name: string, id: number, arg?: string) => call("queue_op", { op: name, id, arg: arg ?? null });
  const open = (kind: string, id: number, extra: Record<string, string> = {}) =>
    call("open_window", { kind, params: { task_id: String(id), ...extra } });

  const tabLabel = (k: Tab) => {
    const name = k==="calendar"?"Calendar":k==="activity"?"Activity":t(`queue.tab_${k}`);
    if (k === "today") return [name, String(queue()?.today.length ?? 0)];
    if (k === "inbox" && queue()?.inbox.length) return [name, String(queue()!.inbox.length)];
    return [name, ""];
  };

  // ------------------------------------------------------------------ card parts

  const Header = (p: { task: TaskCard; rank?: number; active?: boolean; doneTime?: string }) => (
    <div class="row top">
      <Show when={p.rank !== undefined&&hud()?.companion_mode!=="tasks"}>
        <span class={`rank ${p.active ? "on" : ""}`} style={{ "padding-top": "2px" }}>#{p.rank}</span>
      </Show>
      <button class="task-title task-title-open grow wrap" title="Open task details" onClick={()=>void call("open_window",{kind:"details",params:{task_id:String(p.task.id)}})}>{p.task.title}</button>
      <Show when={p.doneTime}>
        <span class="meta due">{p.doneTime}</span>
      </Show>
      <Show when={p.task.due_time}>
        <span class="meta due">{p.task.due_time}</span>
      </Show>
      <Show when={hud()?.companion_mode!=="tasks"}><span class="meta">{t(`kind.${p.task.kind}`)}</span></Show>
    </div>
  );

  const Body = (p: { task: TaskCard; stepIcon?: string }) => (
    <>
      <Show when={p.task.description}>
        <span class="muted wrap">{p.task.description}</span>
      </Show>
      <Show when={p.task.next_step}>
        <StepLine text={p.task.next_step} icon={p.stepIcon} />
      </Show>
      <Show when={p.task.links.length}>
        <ThreadChips taskId={p.task.id} links={p.task.links} />
      </Show>
      <Show when={p.task.subtasks.length}>
        <SubtaskList items={p.task.subtasks} />
      </Show>
    </>
  );

  const ConfirmOr = (p: { task: TaskCard; children: JSX.Element }) => (
    <Show when={confirm() === p.task.id} fallback={p.children}>
      <div class="row tight" style={{ "padding-top": "4px" }}>
        <span class="error grow">{t("queue.delete_confirm", { title: p.task.title })}</span>
        <Btn variant="ghost" label={t("common.cancel")} onClick={() => setConfirm(null)} />
        <Btn icon="trash" tone="danger" label={t("common.delete")} onClick={() => void op("delete", p.task.id).then(() => setConfirm(null))} />
      </div>
    </Show>
  );

  const TaskCardView = (p: { task: TaskCard; rank?: number; total: number; today: boolean; waiting?: boolean }) => {
    const active = () => hud()?.companion_mode!=="tasks" && p.today && p.rank === 1;
    const more = () =>
      popupMenu([
        ...(hud()?.companion_mode==="tasks"?[{text:hud()?.progress_task?.id===p.task.id?"Clear in progress":"Mark in progress",action:()=>void call("set_task_progress",{id:hud()?.progress_task?.id===p.task.id?null:p.task.id})}]:[]),
        { text: t("common.edit"), action: () => void open("edit", p.task.id) },
        ...(p.today ? [{ text: t("queue.to_inbox"), action: () => void op("bucket", p.task.id, "inbox") }] : []),
        "-",
        { text: t("common.delete"), action: () => setConfirm(p.task.id) },
      ]);
    return (
      <div class={`card ${active()||(hud()?.companion_mode==="tasks"&&hud()?.progress_task?.id===p.task.id) ? "active" : p.waiting ? "waiting" : ""}`} onContextMenu={event=>{event.preventDefault();void more();}}>
        <Header task={p.task} rank={p.rank} active={active()} />
        <Show when={active()}>
          <TimeLine progress={hud()?.progress ?? 0} tone={hud()?.tone ?? "paused"} />
        </Show>
        <Body task={p.task} />
        <ConfirmOr task={p.task}>
          <div class="row tight" style={{ "padding-top": "4px" }}>
            <Show
              when={p.today}
              fallback={<Btn variant="primary" icon="arrow-up" label={t("queue.to_today")} onClick={() => void op("bucket", p.task.id, "today")} />}
            >
              <Btn icon="check" tone="done" label={t("hud.done")} onClick={() => void call("complete_task", { id: p.task.id })} />
              <Show when={hud()?.companion_mode!=="tasks"&&(p.rank ?? 1)>1}>
                <Btn icon="to-top" label={t("queue.make_first")} onClick={() => void op("top", p.task.id)} />
              </Show>
            </Show>
            <Btn variant="ghost" icon="link" label={t("queue.thread")} onClick={() => void open("threads", p.task.id)} />
            <Btn variant="ghost" icon="list-checks" label={t("queue.subtask")} onClick={() => void open("subtasks", p.task.id)} />
            <span class="spacer" />
            <Show when={p.today && p.rank}>
              <Btn variant="icon" icon="arrow-up" title={t("queue.move_up")} disabled={(p.rank ?? 1) <= 1} onClick={() => void op("up", p.task.id)} />
              <Btn variant="icon" icon="arrow-down" title={t("queue.move_down")} disabled={(p.rank ?? 1) >= p.total} onClick={() => void op("down", p.task.id)} />
            </Show>
            <Btn variant="icon" icon="more" title={t("queue.more")} onClick={() => void more()} />
          </div>
        </ConfirmOr>
      </div>
    );
  };

  const DoneCard = (p: { task: TaskCard }) => {
    const hasNotes = () => !!(p.task.done_problem || p.task.done_solution || p.task.done_action);
    const more = () =>
      popupMenu([
        { text: t("common.edit"), action: () => void open("edit", p.task.id) },
        { text: t("queue.back_today"), action: () => void op("bucket", p.task.id, "today") },
        "-",
        { text: t("common.delete"), action: () => setConfirm(p.task.id) },
      ]);
    return (
      <div class="card">
        <Header task={p.task} doneTime={(p.task.completed_at ?? "").slice(11, 16)} />
        <Body task={p.task} stepIcon="corner" />
        <Show when={hasNotes()}>
          <div class="notes">
            <For each={[["notes.problem", p.task.done_problem], ["notes.solution", p.task.done_solution], ["notes.action", p.task.done_action]] as const}>
              {([key, val]) => (
                <Show when={val}>
                  <span class="field-label" style={{ margin: 0, "padding-top": "1px" }}>{t(key)}</span>
                  <span class="wrap" style={{ "user-select": "text" }}>{val}</span>
                </Show>
              )}
            </For>
          </div>
        </Show>
        <ConfirmOr task={p.task}>
          <div class="row tight" style={{ "padding-top": "4px" }}>
            <Btn
              variant={hasNotes() ? undefined : "primary"}
              icon="notes"
              label={hasNotes() ? t("queue.edit_notes") : t("queue.add_notes")}
              onClick={() => void open("notes", p.task.id)}
            />
            <Btn variant="ghost" icon="link" label={t("queue.thread")} onClick={() => void open("threads", p.task.id)} />
            <Btn variant="ghost" icon="list-checks" label={t("queue.subtask")} onClick={() => void open("subtasks", p.task.id)} />
            <span class="spacer" />
            <Btn variant="icon" icon="more" title={t("queue.more")} onClick={() => void more()} />
          </div>
        </ConfirmOr>
      </div>
    );
  };

  // ------------------------------------------------------------------ tabs

  const Today = () => {
    const q = () => queue();
    const max = () => q()?.max_active ?? 3;
    const today = () => q()?.today ?? [];
    const waiting = () => Math.max(0, today().length - max());
    const summary = () =>
      hud()?.companion_mode==="tasks"?`${today().length} tasks · ${q()?.done_today??0} done today`:waiting()
        ? t("queue.summary_waiting", { active: Math.min(today().length, max()), max: max(), waiting: waiting(), done: q()?.done_today ?? 0 })
        : t("queue.summary", { active: Math.min(today().length, max()), max: max(), done: q()?.done_today ?? 0 });
    return (
      <>
        <div class="row" style={{ padding: "12px 0 8px" }}>
          <span class="muted grow">{summary()}</span>
          <Show when={hud()?.companion_mode!=="tasks"}><Btn variant="ghost" icon="sort" label={t("queue.sort_quick")} title={t("queue.sort_quick_tip")} onClick={() => void op("sort", 0)} /></Show>
        </div>
        <div class="scroll grow col" style={{ "padding-right": "8px", "padding-bottom": "12px" }}>
          <Show when={today().length} fallback={<div class="empty task-empty"><strong>Your task list is empty</strong><span>Add something to work on. Agent threads are in Activity.</span><Btn icon="plus" variant="primary" label="Add task" onClick={()=>void call("open_window",{kind:"capture",params:{}})}/></div>}>
            <For each={today()}>
              {(task, i) => (
                <>
                  <Show when={hud()?.companion_mode!=="tasks"&&i() === max()}>
                    <div class="divider">{t("queue.waiting_divider", { max: max() })}</div>
                  </Show>
                  <TaskCardView task={task} rank={i() + 1} total={today().length} today waiting={i() >= max()} />
                </>
              )}
            </For>
          </Show>
        </div>
      </>
    );
  };

  const Inbox = () => (
    <div class="scroll grow col" style={{ "padding-right": "8px", "padding-top": "12px", "padding-bottom": "12px" }}>
      <Show when={queue()?.inbox.length} fallback={<div class="empty task-empty"><strong>Nothing saved for later</strong><span>Capture a task and choose Inbox to keep it here.</span><Btn icon="plus" label="Add task" onClick={()=>void call("open_window",{kind:"capture",params:{}})}/></div>}>
        <For each={queue()!.inbox}>{(task) => <TaskCardView task={task} total={queue()!.inbox.length} today={false} />}</For>
      </Show>
    </div>
  );

  const Done = () => (
    <>
      <div class="row" style={{ padding: "12px 0 8px" }}>
        <select class="select" style={{ "min-width": "140px" }} value={scope()} onChange={(e) => setScope(e.currentTarget.value)}>
          <option value="week">{t("queue.scope_week")}</option>
          <option value="today">{t("queue.scope_today")}</option>
          <option value="all">{t("queue.scope_all")}</option>
        </select>
        <span class="muted grow">{t("queue.done_count", { n: done()?.count ?? 0 })}</span>
        <Btn variant="primary" icon="copy" label={t("queue.copy_md")} onClick={async () => setDoneStatus(await call<string>("copy_markdown", { scope: scope() }))} />
        <Btn icon="download" label={t("queue.export_md")} onClick={async () => setDoneStatus(await call<string>("export_markdown", { scope: scope() }))} />
      </div>
      <Show when={doneStatus()}>
        <span class="status wrap" style={{ "padding-bottom": "8px", "user-select": "text" }}>{doneStatus()}</span>
      </Show>
      <div class="scroll grow col" style={{ "padding-right": "8px", "padding-bottom": "12px" }}>
        <Show when={done()?.count} fallback={<div class="empty">{t("queue.done_empty")}</div>}>
          <For each={done()!.groups}>
            {(g) => (
              <>
                <div class="divider">{`${g.day}  ·  ${t("queue.day_count", { n: g.tasks.length })}`}</div>
                <For each={g.tasks}>{(task) => <DoneCard task={task} />}</For>
              </>
            )}
          </For>
        </Show>
      </div>
    </>
  );

  return (
    <div style={{ height: "100vh", display: "flex", "flex-direction": "column", padding: "20px 24px 0", gap: "16px" }}>
      <div class="row">
        <input
          class="input large grow"
          placeholder={t("queue.add_placeholder")}
          value={title()}
          onInput={(e) => setTitle(e.currentTarget.value)}
          onKeyDown={(e) => e.key === "Enter" && void quickAdd()}
        />
        <Show when={hud()?.companion_mode!=="tasks"}><KindPicker value={kind()} onChange={setKind} /></Show>
        <Btn variant="primary" icon="plus" label={t("common.add")} onClick={() => void quickAdd()} />
      </div>
      <div style={{ flex: "1", display: "flex", "flex-direction": "column", "min-height": "0" }}>
        <div class="tabs" role="tablist">
          <For each={TABS}>
            {(k) => (
              <button type="button" role="tab" class={tab() === k ? "on" : ""} onClick={() => setTab(k)}>
                {tabLabel(k)[0]}
                <Show when={tabLabel(k)[1]}>
                  <span class="n">{tabLabel(k)[1]}</span>
                </Show>
              </button>
            )}
          </For>
        </div>
        <Switch>
          <Match when={tab() === "today"}>
            <Show when={hud()?.task&&hud()?.companion_mode!=="tasks"}><div class="row ongoing-summary"><span class={`activity-dot ${hud()?.focus_running?"running":"idle"}`}/><span class="faint">{hud()?.focus_running?"In progress":"Ready"} · {hud()?.timer}</span></div></Show>
            <Today />
          </Match>
          <Match when={tab() === "inbox"}>
            <Inbox />
          </Match>
          <Match when={tab() === "done"}>
            <Done />
          </Match>
          <Match when={tab() === "activity"}><Activity embedded/></Match>
          <Match when={tab() === "calendar"}><Calendar embedded/></Match>
          <Match when={tab() === "settings"}>
            <Settings />
          </Match>
        </Switch>
      </div>
    </div>
  );
}

import { For, Show, createResource, createSignal, type JSX } from "solid-js";
import { call, win, type Task, type TaskCard } from "../api";
import TaskImages,{type TaskImage} from "./TaskImages";
import { t } from "../i18n";
import { Btn, autoGrow, useEscape, useFitWindow } from "../ui";

/** Shared frame for the small task dialogs. */
function Dialog(props: { width: number; title: string; heading?: string; children: JSX.Element; onEnter?: () => void }) {
  let panel: HTMLDivElement | undefined;
  useFitWindow(() => panel, { width: props.width, center: true });
  useEscape(() => void win.close());
  const onKey = (e: KeyboardEvent) => {
    const target=e.target as HTMLElement;
    const textInput=target.tagName==="INPUT"&&(target as HTMLInputElement).type==="text";
    if (props.onEnter && e.key === "Enter" && (textInput || e.ctrlKey)) {
      e.preventDefault();
      props.onEnter();
    }
  };
  return (
    <div ref={panel} class="panel dialog task-editor" style={{ width: `${props.width}px` }} onKeyDown={onKey}>
      <div class="dialog-head">
        <span class="title">{props.title}</span>
        <Show when={props.heading}>
          <span class="muted wrap">{props.heading}</span>
        </Show>
      </div>
      {props.children}
    </div>
  );
}

const focusSoon = (el: HTMLElement) => setTimeout(() => el.focus(), 40);

// ------------------------------------------------------------------------------ next step

export function Step() {
  const [task] = createResource(() => call<Task | null>("active_task"));
  const [text, setText] = createSignal<string | null>(null);
  const value = () => text() ?? task()?.next_step ?? "";
  const save = async () => {
    const tk = task();
    if (tk) await call("update_task", { id: tk.id, next_step: value().trim() });
    await win.close();
  };
  return (
    <Show when={task.state === "ready"}>
      <Dialog width={460} title={t("step.title")} heading={t("step.label", { title: task()?.title ?? "" })} onEnter={() => void save()}>
        <input ref={focusSoon} class="input large" placeholder={t("step.placeholder")} value={value()} onInput={(e) => setText(e.currentTarget.value)} />
        <div class="dialog-foot">
          <span class="spacer" />
          <Btn variant="ghost" label={t("common.cancel")} onClick={() => void win.close()} />
          <Btn variant="primary" label={t("common.save")} onClick={() => void save()} />
        </div>
      </Dialog>
    </Show>
  );
}

// ------------------------------------------------------------------------------ timebox finished

export function Timebox() {
  const [task] = createResource(() => call<Task | null>("active_task"));
  const [text, setText] = createSignal<string | null>(null);
  const crumb = () => (text() ?? task()?.next_step ?? "").trim();
  const act = async (action: "done" | "extend" | "rotate") => {
    const tk = task();
    if (tk) await call("timebox_action", { action, task_id: tk.id, breadcrumb: crumb() });
    await win.close();
  };
  return (
    <Show when={task.state === "ready"}>
      <Dialog width={500} title={t("timebox.title")} heading={t("timebox.heading", { title: task()?.title ?? "" })} onEnter={() => void act("extend")}>
        <input ref={focusSoon} class="input large" placeholder={t("timebox.placeholder")} value={task()?.next_step ?? ""} onInput={(e) => setText(e.currentTarget.value)} />
        <div class="dialog-foot">
          <span class="spacer" />
          <Btn icon="arrow-down" label={t("timebox.rotate")} onClick={() => void act("rotate")} />
          <Btn variant="primary" icon="play" label={t("timebox.extend")} onClick={() => void act("extend")} />
          <Btn icon="check" tone="done" label={t("timebox.done")} onClick={() => void act("done")} />
        </div>
      </Dialog>
    </Show>
  );
}

// ------------------------------------------------------------------------------ done notes

export function Notes(props: { params: Record<string, string> }) {
  const id = Number(props.params.task_id);
  const just = props.params.just === "1";
  const [task] = createResource(() => call<TaskCard | null>("get_task", { id }));
  const fields = [
    { key: "problem", label: "notes.problem", hint: "notes.problem_hint", init: (x: Task) => x.done_problem },
    { key: "solution", label: "notes.solution", hint: "notes.solution_hint", init: (x: Task) => x.done_solution },
    { key: "action", label: "notes.action", hint: "notes.action_hint", init: (x: Task) => x.done_action },
  ] as const;
  const values: Record<string, string> = {};
  const save = async () => {
    const tk = task();
    if (!tk) return;
    await call("save_done_notes", {
      id,
      problem: values.problem ?? tk.done_problem,
      solution: values.solution ?? tk.done_solution,
      action: values.action ?? tk.done_action,
    });
    await win.close();
  };
  return (
    <Show when={task()}>
      <Dialog
        width={540}
        title={t("notes.title")}
        heading={just ? t("notes.heading_done", { title: task()!.title }) : t("notes.heading", { title: task()!.title })}
      >
        <span class="muted wrap">{t("notes.sub")}</span>
        <For each={fields}>
          {(f, i) => (
            <>
              <span class="field-label">{t(f.label)}</span>
              <textarea
                ref={(el) => {
                  autoGrow(el, 58, 140);
                  if (i() === 0) focusSoon(el);
                }}
                class="textarea"
                placeholder={t(f.hint)}
                value={f.init(task()!)}
                onInput={(e) => (values[f.key] = e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && e.ctrlKey) {
                    e.preventDefault();
                    void save();
                  }
                }}
              />
            </>
          )}
        </For>
        <div class="dialog-foot">
          <span class="spacer" />
          <Btn variant="ghost" label={just ? t("common.skip") : t("common.cancel")} onClick={() => void win.close()} />
          <Btn variant="primary" icon="check" label={t("notes.save")} onClick={() => void save()} />
        </div>
      </Dialog>
    </Show>
  );
}

// ------------------------------------------------------------------------------ edit task

export function EditTask(props: { params: Record<string, string> }) {
  const id = Number(props.params.task_id);
  const [task] = createResource(() => call<TaskCard | null>("get_task", { id }));
  const [imageBusy,setImageBusy]=createSignal(false);
  const [images,setImages]=createSignal<TaskImage[]>([]);
  const [loadedImages]=createResource(async()=>{const result=await call<TaskImage[]>("task_images",{id});setImages(result);return true;});
  const [settings]=createResource(()=>call<{settings:Record<string,string>}>("settings_view"));
  const focusMode=()=>!!settings()&&settings()!.settings.companion_mode!=="tasks";
  const [kind, setKind] = createSignal<string | null>(null);
  const [error,setError]=createSignal("");
  const [saving,setSaving]=createSignal(false);
  let notesInput: HTMLTextAreaElement|undefined;
  const v: Record<string, string> = {};
  const save = async () => {
    const tk = task();
    if (!tk||saving()||imageBusy()||!loadedImages()) return;
    if(!(v.title??tk.title).trim()){setError("Enter a task title to continue.");return;}
    const due=v.due??tk.due_time;
    if(due&&!/^([01]\d|2[0-3]):[0-5]\d$/.test(due)){setError("Enter the due time as HH:MM, for example 14:00.");return;}
    setSaving(true);setError("");
    try {
      await call("update_task", {id,images:images(),title:(v.title??tk.title).trim(),kind:kind()??tk.kind,next_step:v.step??tk.next_step,due_time:due,scheduled_date:v.date??tk.scheduled_date,description:v.desc??tk.description});
      await win.close();
    }catch(error){setError(String(error));}finally{setSaving(false);}
  };
  return <Show when={task()}><Dialog width={460} title="Edit task" onEnter={()=>void save()}>
    <label class="form-field" for="edit-title"><span class="field-label">Task title</span><input id="edit-title" ref={focusSoon} class="input large" value={task()!.title} onInput={e=>(v.title=e.currentTarget.value)}/></label>
    <div class={focusMode()?"form-columns":"col"}>
<Show when={focusMode()}>      <label class="form-field" for="edit-kind"><span class="field-label">Task size</span><select id="edit-kind" class="select" value={kind()??task()!.kind} onChange={e=>setKind(e.currentTarget.value)}><option value="support">Quick task</option><option value="major">Larger task</option></select></label></Show>
      <label class="form-field" for="edit-date"><span class="field-label">Scheduled date</span><input id="edit-date" class="input" type="date" value={task()!.scheduled_date} onInput={e=>(v.date=e.currentTarget.value)}/></label>
    </div>
    <div class="form-field"><label class="field-label" for="edit-notes">Notes</label><div class="notes-editor"><textarea id="edit-notes" ref={el=>{notesInput=el;autoGrow(el,64,140);}} class="textarea" value={task()!.description} onInput={e=>(v.desc=e.currentTarget.value)}/><Show when={loadedImages()} fallback={<span class="field-help">{loadedImages.error?"Unable to load images. Reopen this task to try again.":"Loading images…"}</span>}><TaskImages images={images()} onChange={setImages} disabled={saving()} editor={()=>notesInput} onBusyChange={setImageBusy}/></Show></div><span class="field-help">Write a note or paste an image · Ctrl+V</span></div>
    <details class="capture-details" open={!!(task()!.next_step||task()!.due_time)}><summary>More details</summary><div class="col">
    <label class="form-field" for="edit-step"><span class="field-label">Next step</span><input id="edit-step" class="input" placeholder="Next action" value={task()!.next_step} onInput={e=>(v.step=e.currentTarget.value)}/></label>
    <label class="form-field" for="edit-due"><span class="field-label">Due time · optional</span><input id="edit-due" class="input" type="time" value={task()!.due_time} onInput={e=>(v.due=e.currentTarget.value)}/></label>
    </div></details>
    <Show when={error()}><div class="form-error" role="alert">{error()}</div></Show>
    <div class="dialog-foot"><span class="spacer"/><Btn variant="ghost" label="Cancel" disabled={saving()} onClick={()=>void win.close()}/><Btn variant="primary" label={saving()?"Saving…":"Save changes"} disabled={saving()||imageBusy()||!loadedImages()} onClick={()=>void save()}/></div>
  </Dialog></Show>;
}


export function TaskDetails(props:{params:Record<string,string>}) {
 const id=Number(props.params.task_id);
 const [data]=createResource(async()=>{const [task,images]=await Promise.all([call<TaskCard|null>("get_task",{id}),call<TaskImage[]>("task_images",{id})]);return {task,images};});
 const field=(name:string,value:string)=><div class="form-field"><span class="field-label">{name}</span><div class="detail-value">{value}</div></div>;
 return <Dialog width={460} title="Task details"><Show when={data.error}><div role="alert" class="form-error">Could not load task details.</div></Show><Show when={data()?.task} fallback={<Show when={!data.error}><span class="faint">{data.loading?"Loading task…":"Task not found"}</span></Show>}>{task=><div class="task-detail-content">
  {field("Task",task().title)}{field("Status",task().bucket==="done"?"Completed":task().bucket==="inbox"?"Inbox":"Today")}{field("Type",task().kind==="major"?"Larger task":"Quick task")}{field("Scheduled date",task().scheduled_date||"Not scheduled")}
  <Show when={task().due_time}>{field("Due time",task().due_time)}</Show><Show when={task().next_step}>{field("Next step",task().next_step)}</Show>
  {field("Notes",task().description||"No notes")}<TaskImages images={data()?.images??[]} onChange={()=>{}} disabled={true} readOnly={true} editor={()=>undefined}/>
  <Show when={task().subtasks.length}>{field("Subtasks",task().subtasks.map(item=>`${item.is_done?"[x]":"[ ]"} ${item.title}`).join("\n"))}</Show>
  <Show when={task().links.length}><div class="form-field"><span class="field-label">Linked threads</span><For each={task().links}>{link=><Btn variant="link" label={link.thread_title} onClick={()=>void call("open_bb",{thread_id:link.thread_id})}/>}</For></div></Show>
  <Show when={task().completed_at}>{field("Completed",task().completed_at!)}</Show><For each={[["Problem",task().done_problem],["Solution",task().done_solution],["Action",task().done_action]]}>{([name,value])=><Show when={value}>{field(name,value)}</Show>}</For>
 </div>}</Show><div class="dialog-foot"><Btn label="Close" variant="ghost" onClick={()=>void win.close()}/><span class="spacer"/><Show when={data()?.task}><Btn label="Edit task" onClick={()=>void call("open_window",{kind:"edit",params:{task_id:String(id)}}).then(()=>win.close())}/></Show></div></Dialog>;
}

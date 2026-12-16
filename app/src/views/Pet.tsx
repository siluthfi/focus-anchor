import WorkingMarker from "./WorkingMarker";
import {For,Show,createSignal,onCleanup,onMount} from "solid-js";
import {call,on,popupMenu,win,type HudView,type QueueView} from "../api";
import {Btn,useNavigationShortcuts} from "../ui";
import {type Session} from "../companion";
import {ProviderIcon,ThreadRows} from "./Activity";

export default function Companion(){
 const [animate,setAnimate]=createSignal(true),[mode,setMode]=createSignal("tasks"),[width,setWidth]=createSignal(320),[queue,setQueue]=createSignal<QueueView|null>(null),[hud,setHud]=createSignal<HudView|null>(null),[sessions,setSessions]=createSignal<Session[]>([]),[tasksOpen,setTasksOpen]=createSignal(false),[activityOpen,setActivityOpen]=createSignal(false),[date,setDate]=createSignal(new Date()),[deleting,setDeleting]=createSignal<number|null>(null);
 let root:HTMLDivElement|undefined,disposed=false;
 const stops:(()=>void)[]=[];
 const open=(kind:string,params:Record<string,string>={})=>call("open_window",{kind,params});
 const refresh=()=>call<QueueView>("queue_view").then(setQueue);
 const settings=()=>call<{settings:Record<string,string>}>("settings_view").then(data=>{setAnimate(data.settings.activity_animation!=="0");setMode(data.settings.companion_mode==="tasks"?"tasks":"focus");setWidth(Math.max(280,Math.min(440,Number(data.settings.companion_width)||320)));});
 const live=()=>sessions().filter(session=>session.status==="running"||session.status==="waiting");
 const toggleTasks=()=>{if(mode()!=="tasks"){void open("queue",{tab:"today"});return;}setTasksOpen(!tasksOpen());if(tasksOpen())setActivityOpen(false);};
 const toggleActivity=()=>{setActivityOpen(!activityOpen());if(activityOpen())setTasksOpen(false);};
 const done=(id:number)=>void call("complete_task",{id}).then(refresh);
 const taskMenu=(id:number)=>popupMenu([
  {text:hud()?.progress_task?.id===id?"Clear in progress":"Mark in progress",action:()=>void call("set_task_progress",{id:hud()?.progress_task?.id===id?null:id}).then(async()=>setHud(await call<HudView>("hud_view")))},
  {text:"Edit",action:()=>void open("edit",{task_id:String(id)})},
  {text:"Subtasks",action:()=>void open("subtasks",{task_id:String(id)})},
  {text:"Move to Inbox",action:()=>void call("queue_op",{op:"bucket",id,arg:"inbox"}).then(refresh)},
  "-",{text:"Delete task…",action:()=>setDeleting(id)},
 ]);
 const menu=()=>popupMenu([
  {text:"All tasks",action:()=>void open("queue",{tab:"today"})},
  {text:"Activity",action:()=>void open("activity")},
  {text:"Calendar",action:()=>void open("calendar")},
  {text:"Settings",action:()=>void open("queue",{tab:"settings"})},
  ...(mode()==="focus"?["-" as const,{text:"Interrupt task",action:()=>void open("capture",{sela:"1"})},{text:"Back to work",action:()=>void call("return_to_work")},{text:"Subtasks",action:()=>{if(hud()?.task)void open("subtasks",{task_id:String(hud()!.task!.id)});}},{text:"Linked BB threads",action:()=>{if(hud()?.task)void open("threads",{task_id:String(hud()!.task!.id)});}}]:[]),
  "-",{text:"Hide Anchor",action:()=>void call("pet_hide")},
 ]);
 useNavigationShortcuts({capture:()=>void open("capture"),tasks:toggleTasks,activity:toggleActivity,calendar:()=>void open("calendar"),settings:()=>void open("queue",{tab:"settings"})});
 const key=(event:KeyboardEvent)=>{if(event.key==="Escape"){setTasksOpen(false);setActivityOpen(false);}};
 let press:{x:number;y:number}|null=null;
 const down=(event:PointerEvent)=>{if(event.button===0&&!(event.target as HTMLElement).closest("button,input,a"))press={x:event.screenX,y:event.screenY};};
 const move=(event:PointerEvent)=>{if(press&&event.buttons&1&&Math.abs(event.screenX-press.x)+Math.abs(event.screenY-press.y)>4){press=null;void win.drag();}};
 const subscribe=async<T,>(event:string,handler:(value:T)=>void)=>{const stop=await on<T>(event,handler);if(disposed)stop();else stops.push(stop);};
 onMount(async()=>{
  window.addEventListener("keydown",key);
  const observer=new ResizeObserver(()=>{if(root)void win.sizeFromBottom(root.getBoundingClientRect().width,root.getBoundingClientRect().height).then(()=>win.keepOnScreen());});if(root)observer.observe(root);stops.push(()=>observer.disconnect());
  const clock=setInterval(()=>setDate(new Date()),60000);stops.push(()=>clearInterval(clock));
  await Promise.all([settings(),refresh(),call<HudView>("hud_view").then(setHud),call<Session[]>("activity_sessions").then(setSessions),subscribe<HudView>("fa://hud",setHud),subscribe<Session[]>("fa://activity",setSessions),subscribe("fa://changed",()=>{void settings();void refresh();})]);
  if(!disposed)await win.show(false);
 });
 onCleanup(()=>{disposed=true;window.removeEventListener("keydown",key);stops.forEach(stop=>stop());});
 return <div ref={root} class="task-companion" style={{width:`${width()}px`}} onContextMenu={event=>{event.preventDefault();void menu();}}><div class="companion-panel">
  <Show when={mode()==="tasks"&&hud()?.progress_task}><div class="companion-progress"><span class="progress-label">In progress</span><span class="ellipsis grow" title={hud()!.progress_task!.title}>{hud()!.progress_task!.title}</span><Btn icon="check" variant="icon" title="Complete task" onClick={()=>done(hud()!.progress_task!.id)}/></div></Show>
  <header class="anchor-bar" onPointerDown={down} onPointerMove={move} onPointerUp={()=>{press=null;}} title="Drag to move Anchor"><span class="drag-grip">⠿</span><span class="grow">Anchor</span><time>{date().toLocaleDateString("en-GB",{day:"2-digit",month:"short"})}</time><Btn icon="plus" variant="icon" title="Add task · Ctrl+N" onClick={()=>void open("capture")}/><nav class="companion-navigation" aria-label="Anchor views"><Btn label={`Tasks ${queue()?.today.length??0}`} title={mode()==="tasks"?"Show or hide tasks · Ctrl+1":"Open task manager · Ctrl+1"} controls={mode()==="tasks"&&tasksOpen()?"companion-tasks":undefined} expanded={mode()==="tasks"?tasksOpen():undefined} onClick={toggleTasks}/><Btn label={`Activity ${live().length}`} title="Show or hide Activity · Ctrl+2" expanded={activityOpen()} controls={activityOpen()?"companion-activity":undefined} onClick={toggleActivity}/></nav><Btn icon="more" variant="icon" title="More options" onClick={()=>void menu()}/></header>
  <Show when={mode()==="focus"&&hud()?.task}><div class="compact-focus"><div class="row"><Show when={hud()?.focus_running} fallback={<span class="state-marker">[ ]</span>}><WorkingMarker primary={true} animate={animate()}/></Show><button class="task-title-open grow ellipsis" title="Open task details" onClick={()=>void open("details",{task_id:String(hud()!.task!.id)})}>{hud()!.task!.title}</button><span class="mono faint">{hud()!.focus_timer}</span><Btn variant="ghost" label="Guard" title={`${hud()?.guard_status} · click for Settings`} onClick={()=>void open("queue",{tab:"settings"})}/></div><div class="row"><Btn icon={hud()?.focus_running?"pause":"play"} label={hud()?.focus_running?"Pause":"Start"} onClick={()=>void call("toggle_focus")}/><Btn icon="check" label="Done" onClick={()=>void call("complete_active")}/><span class="spacer"/><Btn icon="undo" variant="icon" title="Back to work window" onClick={()=>void call("return_to_work")}/><Btn icon="zap" variant="icon" title="Interrupt task" onClick={()=>void open("capture",{sela:"1"})}/><Btn icon="pencil" variant="icon" title="Edit task" onClick={()=>void open("edit",{task_id:String(hud()!.task!.id)})}/></div><Show when={hud()!.task!.next_step}><div class="field-help ellipsis">{hud()!.task!.next_step}</div></Show><Show when={hud()?.guard_status&&!hud()!.guard_status.startsWith("Guard")}><div class="field-help guard-warning">{hud()!.guard_status}</div></Show><Show when={hud()?.banner}><div class="field-help">{hud()!.banner}</div></Show></div></Show>
  <Show when={!activityOpen()&&live()[0]}>{session=><button type="button" class="live-agent" onClick={toggleActivity} title="Open active agents · Ctrl+2"><Show when={session().status==="running"} fallback={<span class="state-marker" role="img" aria-label="Needs input" title="Needs input">[?]</span>}><WorkingMarker primary={!hud()?.focus_running} animate={animate()}/></Show><ProviderIcon source={session().source}/><span class="ellipsis grow">{session().title}</span><Show when={live().length>1}><span>+{live().length-1}</span></Show></button>}</Show>
  <Show when={mode()==="tasks"&&tasksOpen()}><section class="companion-tasks" id="companion-tasks" aria-label="Tasks for today"><div class="tray-heading">{queue()?.today.length??0} {(queue()?.today.length??0)===1?"task":"tasks"} for today</div><For each={queue()?.today.slice(0,3)} fallback={<div class="field-help tray-heading">No tasks yet</div>}>{task=><div class="compact-task" onContextMenu={event=>{event.preventDefault();event.stopPropagation();void taskMenu(task.id);}}><button type="button" class="task-title-open ellipsis grow" title="Open task details" onClick={()=>void open("details",{task_id:String(task.id)})}>{task.title}</button><Show when={deleting()!==task.id} fallback={<div class="row"><Btn label="Cancel" onClick={()=>setDeleting(null)}/><Btn label="Delete" tone="danger" onClick={()=>void call("queue_op",{op:"delete",id:task.id}).then(()=>{setDeleting(null);void refresh();})}/></div>}><div class="row task-row-actions"><Btn icon="check" label="Done" title="Complete task" onClick={()=>done(task.id)}/><Btn icon="pencil" variant="icon" title="Edit task" onClick={()=>void open("edit",{task_id:String(task.id)})}/><Btn icon="more" variant="icon" title="More task actions" onClick={()=>void taskMenu(task.id)}/></div></Show></div>}</For><div class="row tray-footer"><Btn label="All tasks" variant="ghost" onClick={()=>void open("queue",{tab:"today"})}/><span class="spacer"/><Btn icon="chevron-up" variant="icon" title="Hide tasks" onClick={toggleTasks}/></div></section></Show>
  <Show when={activityOpen()}><section class="companion-tray" id="companion-activity" aria-label="Active agents"><Show when={live().length>0} fallback={<div class="row activity-empty-row"><span class="faint grow">No active agents</span><Btn label="All activity" variant="ghost" onClick={()=>void open("activity")}/></div>}><ThreadRows sessions={live().slice(0,3)} animate={animate()&&!hud()?.focus_running}/><div class="row tray-footer"><Btn label="All activity" variant="ghost" onClick={()=>void open("activity")}/><span class="spacer"/><Btn icon="chevron-up" variant="icon" title="Hide activity" onClick={toggleActivity}/></div></Show></section></Show>
 </div></div>;
}

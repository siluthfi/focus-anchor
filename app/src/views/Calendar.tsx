import { For,Show,createEffect,createSignal,onCleanup,onMount } from "solid-js";
import { call,on,win,type TaskCard,type HudView } from "../api";
import { Btn,Icon,useEscape } from "../ui";
export function localDate(date=new Date()){return `${date.getFullYear()}-${String(date.getMonth()+1).padStart(2,"0")}-${String(date.getDate()).padStart(2,"0")}`;}
type CalendarData={date:string;tasks:TaskCard[];counts:Record<string,number>};
export default function Calendar(props:{embedded?:boolean;params?:Record<string,string>}={}){
 const [day,setDay]=createSignal(localDate()),[month,setMonth]=createSignal(localDate().slice(0,7)),[data,setData]=createSignal<CalendarData>({date:localDate(),tasks:[],counts:{}}),[hud,setHud]=createSignal<HudView|null>(null),[error,setError]=createSignal("");
 let gone=false,sequence=0;const stops:(()=>void)[]=[];
 const refresh=async()=>{const request=++sequence;try{const result=await call<CalendarData>("calendar_view",{date:day(),month:month()});if(!gone&&request===sequence){setData(result);setError("");}}catch(e){if(!gone)setError(String(e));}};
 createEffect(()=>{day();month();void refresh();});
 onCleanup(()=>{gone=true;stops.forEach(stop=>stop());});
 onMount(async()=>{const changed=await on("fa://changed",()=>void refresh()),status=await on<HudView>("fa://hud",setHud);if(gone){changed();status();}else stops.push(changed,status);setHud(await call<HudView>("hud_view"));if(!props.embedded)await win.show();});
 if(!props.embedded)useEscape(()=>void win.close());
 const monthDate=()=>new Date(`${month()}-01T12:00:00`);
 const moveMonth=(delta:number)=>{const next=monthDate();next.setMonth(next.getMonth()+delta);setMonth(localDate(next).slice(0,7));setDay(localDate(next));};
 const dates=()=>{const first=monthDate(),offset=(first.getDay()+6)%7,length=new Date(first.getFullYear(),first.getMonth()+1,0).getDate();return Array.from({length:Math.ceil((offset+length)/7)*7},(_,index)=>index<offset||index>=offset+length?"":`${month()}-${String(index-offset+1).padStart(2,"0")}`);};
 const choose=(date:string)=>{setDay(date);setMonth(date.slice(0,7));};
 const key=(event:KeyboardEvent,date:string)=>{const delta=({ArrowLeft:-1,ArrowRight:1,ArrowUp:-7,ArrowDown:7} as Record<string,number>)[event.key];if(!delta)return;event.preventDefault();const next=new Date(`${date}T12:00:00`);next.setDate(next.getDate()+delta);choose(localDate(next));queueMicrotask(()=>document.querySelector<HTMLButtonElement>(`button[data-date="${localDate(next)}"]`)?.focus());};
 const openTask=(task:TaskCard)=>call("open_window",{kind:task.bucket==="done"?"notes":"edit",params:{task_id:String(task.id)}});
 const status=(task:TaskCard)=>task.bucket==="done"?"Done":hud()?.task?.id===task.id&&hud()?.focus_running?"In progress":task.scheduled_date>localDate()?"Planned":task.bucket==="inbox"?"Inbox":"Queued";
 return <div class={`panel dialog calendar-page ${props.embedded?"embedded":""}`}>
  <Show when={!props.embedded}><div class="row" data-tauri-drag-region><h1 class="title grow" data-tauri-drag-region>Calendar</h1><Btn icon="x" variant="icon" title="Close" onClick={()=>void win.close()}/></div></Show>
  <div class="row"><Btn icon="arrow-left" variant="icon" title="Previous month" onClick={()=>moveMonth(-1)}/><span class="heading grow">{new Intl.DateTimeFormat("en",{month:"long",year:"numeric"}).format(monthDate())}</span><Btn label="Today" variant="ghost" onClick={()=>choose(localDate())}/><Btn icon="arrow-right" variant="icon" title="Next month" onClick={()=>moveMonth(1)}/></div>
  <div class="calendar-grid" aria-label="Task dates"><For each={["Mon","Tue","Wed","Thu","Fri","Sat","Sun"]}>{label=><span class="faint calendar-weekday">{label}</span>}</For><For each={dates()}>{date=><Show when={date} fallback={<span/>}><button type="button" data-date={date} class="calendar-day" classList={{selected:day()===date,today:date===localDate()}} aria-label={`${date}${data().counts[date]?`, ${data().counts[date]} tasks`:""}`} aria-pressed={day()===date} tabIndex={day()===date?0:-1} onKeyDown={e=>key(e,date)} onClick={()=>setDay(date)}><span>{Number(date.slice(-2))}</span><Show when={data().counts[date]}><span class="calendar-task-count">{data().counts[date]}</span></Show></button></Show>}</For></div>
  <div class="row"><span class="heading grow">{new Intl.DateTimeFormat("en",{weekday:"short",day:"numeric",month:"short"}).format(new Date(`${day()}T12:00:00`))}</span><Btn icon="plus" label="Add task" onClick={()=>void call("open_window",{kind:"capture",params:{date:day()}})}/></div>
  <Show when={error()}><p class="error" role="alert">{error()}</p></Show>
  <div class="scroll grow calendar-tasks"><For each={data().tasks} fallback={<p class="faint">No tasks on this date</p>}>{task=><button type="button" class="calendar-task" onClick={()=>void openTask(task)}><Icon name={task.bucket==="done"?"check":"square"} size={15}/><span class="col grow" style={{gap:"2px"}}><span class="thread-title">{task.title}</span><Show when={task.next_step}><span class="faint">{task.next_step}</span></Show></span><span class="faint">{status(task)}</span></button>}</For></div>
 </div>;
}

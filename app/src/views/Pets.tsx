import { For,Show,createSignal,onCleanup,onMount } from "solid-js";
import { call,win } from "../api";
import { Btn,useEscape } from "../ui";
import { type PetInfo,type PetPackage,loadSheet,drawFrame } from "../companion";
function Preview(props:{pet:PetPackage}){
 let canvas:HTMLCanvasElement|undefined;
 const [error,setError]=createSignal(false);
 onMount(()=>{
  let gone=false;
  const observer=new IntersectionObserver(entries=>{if(entries.some(e=>e.isIntersecting)){
   observer.disconnect();
   void loadSheet(props.pet,72).then(sheet=>{if(!gone&&canvas){canvas.width=sheet.width;canvas.height=sheet.height;drawFrame(canvas,sheet,"idle",0);}sheet.image.close();}).catch(()=>setError(true));
  }});
  if(canvas)observer.observe(canvas);
  onCleanup(()=>{gone=true;observer.disconnect();});
 });
 return <div class="pet-choice-preview"><Show when={!error()} fallback={<span class="faint">Unavailable</span>}><canvas ref={canvas} width="72" height="80" aria-label={`${props.pet.name} preview`}/></Show></div>;
}
export default function Pets(){
 const [pets,setPets]=createSignal<PetPackage[]>([]),[selected,setSelected]=createSignal("none"),[query,setQuery]=createSignal(""),[error,setError]=createSignal(""),[busy,setBusy]=createSignal(false);
 const refresh=async()=>{const info=await call<PetInfo>("pet_init");setPets(info.pets);setSelected(info.pet?.id??"none");};
 onMount(async()=>{await refresh();await win.show();});useEscape(()=>void win.close());
 const options=()=>[{id:"none",name:"None",source:"Controls only"},...pets().map(p=>({...p,name:p.name}))].filter(p=>`${p.name} ${p.source}`.toLowerCase().includes(query().toLowerCase()));
 const importPet=async()=>{setBusy(true);setError("");try{const id=await call<string|null>("import_pet");if(id){await refresh();setQuery("");setSelected(id);}}catch(e){setError(String(e));}finally{setBusy(false);}};
 const apply=async()=>{setError("");try{await call("select_pet",{id:selected()});await win.close();}catch(e){setError(String(e));}};
 const move=(event:KeyboardEvent,index:number)=>{const delta=({ArrowRight:1,ArrowLeft:-1,ArrowDown:3,ArrowUp:-3} as Record<string,number>)[event.key];if(!delta)return;event.preventDefault();const next=Math.max(0,Math.min(options().length-1,index+delta));setSelected(options()[next].id);(event.currentTarget as HTMLElement).parentElement?.querySelectorAll<HTMLButtonElement>("button")[next]?.focus();};
 return <div class="panel dialog pet-picker-page"><div class="row" data-tauri-drag-region><h1 class="title grow" data-tauri-drag-region>Choose pet</h1><Btn icon="x" variant="icon" title="Close" onClick={()=>void win.close()}/></div>
  <div class="row"><input class="input grow" type="search" aria-label="Search pets" placeholder="Search pets" value={query()} onInput={e=>setQuery(e.currentTarget.value)}/><Btn label="Import…" disabled={busy()} onClick={()=>void importPet()}/></div>
  <div class="pet-choices scroll grow" role="radiogroup" aria-label="Pet"><For each={options()}>{(option,index)=><button type="button" class="pet-choice" role="radio" aria-checked={selected()===option.id} tabIndex={selected()===option.id?0:-1} onClick={()=>setSelected(option.id)} onKeyDown={e=>move(e,index())}>
   <Show when={pets().find(p=>p.id===option.id)} fallback={<div class="pet-choice-preview"><span class="faint">No companion</span></div>}>{pet=><Preview pet={pet()}/>}</Show>
   <span class="pet-choice-name ellipsis">{option.name}</span><span class="faint ellipsis">{option.source==="Default"?"Default":option.source}</span>
  </button>}</For></div>
  <Show when={error()}><p class="error" role="alert">{error()}</p></Show>
  <div class="row dialog-foot"><Btn label="Cancel" variant="ghost" onClick={()=>void win.close()}/><span class="spacer"/><Btn label="Use pet" variant="primary" disabled={busy()} onClick={()=>void apply()}/></div>
 </div>;
}

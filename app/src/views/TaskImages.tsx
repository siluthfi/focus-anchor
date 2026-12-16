import { For,Show,createSignal,onCleanup,onMount } from "solid-js";
import { Btn } from "../ui";
export type TaskImage={name:string;mime:string;bytes:number[]};
function Thumbnail(props:{image:TaskImage;remove:()=>void;open:(url:string)=>void;disabled:boolean;readOnly?:boolean}){
 const url=URL.createObjectURL(new Blob([Uint8Array.from(props.image.bytes)],{type:props.image.mime}));
 onCleanup(()=>URL.revokeObjectURL(url));
 return <div class="task-image"><button type="button" title={`View ${props.image.name}`} onClick={()=>props.open(url)}><img src={url} alt={props.image.name}/></button><Show when={!props.readOnly}><Btn label="Remove" variant="ghost" disabled={props.disabled} onClick={props.remove}/></Show></div>;
}
export default function TaskImages(props:{images:TaskImage[];onChange:(images:TaskImage[])=>void;disabled:boolean;editor:()=>HTMLTextAreaElement|undefined;onBusyChange?:(busy:boolean)=>void;readOnly?:boolean}){
 const [error,setError]=createSignal("");const [loading,setLoading]=createSignal(false);const [zoom,setZoom]=createSignal("");
 let editor:HTMLTextAreaElement|undefined;
 const add=async(files:File[])=>{
  if(props.disabled||loading())return;
  setError("");setLoading(true);props.onBusyChange?.(true);
  try{
   if(files.length+props.images.length>6)throw new Error("A task can have up to 6 images.");
   const added:TaskImage[]=[];
   for(const file of files){
    if(file.size>10*1024*1024)throw new Error("Each image must be 10 MB or smaller.");
    if(!["image/png","image/jpeg","image/webp"].includes(file.type))throw new Error("Choose a PNG, JPEG, or WebP image.");
    added.push({name:file.name,mime:file.type,bytes:Array.from(new Uint8Array(await file.arrayBuffer()))});
   }
   props.onChange([...props.images,...added]);
  }catch(e){setError(String(e));}finally{setLoading(false);props.onBusyChange?.(false);}
 };
 const paste=(event:ClipboardEvent)=>{const files=Array.from(event.clipboardData?.files??[]).filter(file=>file.type.startsWith("image/"));if(files.length){event.preventDefault();void add(files);}};
 const key=(event:KeyboardEvent)=>{if(zoom()&&event.key==="Escape"){event.preventDefault();event.stopImmediatePropagation();setZoom("");}};
 onMount(()=>{editor=props.editor();editor?.addEventListener("paste",paste);window.addEventListener("keydown",key,true);});
 onCleanup(()=>{editor?.removeEventListener("paste",paste);window.removeEventListener("keydown",key,true);});
 return <div class="task-images" classList={{"has-images":props.images.length>0}}><Show when={loading()}><span class="field-help">Loading image…</span></Show><Show when={error()}><div class="form-error" role="alert">{error()}</div></Show><div class="task-image-strip"><For each={props.images}>{(image,index)=><Thumbnail image={image} open={setZoom} remove={()=>props.onChange(props.images.filter((_,i)=>i!==index()))} disabled={props.disabled} readOnly={props.readOnly}/>}</For></div><Show when={zoom()}><div class="task-image-lightbox" role="dialog" aria-modal="true" aria-label="Image preview" onClick={()=>setZoom("")}><Btn label="Close preview" onClick={()=>setZoom("")}/><img src={zoom()} alt="Task attachment"/></div></Show></div>;
}

import {createSignal,onCleanup,createEffect} from "solid-js";

// CSS animates only the primary visible indicator; its accessible name stays stable.
export default function WorkingMarker(props:{animate?:boolean;primary?:boolean}) {
 const [visible,setVisible]=createSignal(true),[pageVisible,setPageVisible]=createSignal(!document.hidden);
 let element:HTMLSpanElement|undefined;
 createEffect(()=>{
  if(!props.primary)return;
  const visibility=()=>setPageVisible(!document.hidden);
  visibility();
  document.addEventListener("visibilitychange",visibility);
  const observer=new IntersectionObserver(entries=>setVisible(entries[0]?.isIntersecting??false));
  if(element)observer.observe(element);
  onCleanup(()=>{observer.disconnect();document.removeEventListener("visibilitychange",visibility);});
 });
 return <span ref={element} class="state-marker working-marker" role="img" aria-label="Working" title="Working" classList={{"is-animated":props.animate!==false&&!!props.primary&&visible()&&pageVisible()}}><span class="working-frames" aria-hidden="true"/></span>;
}

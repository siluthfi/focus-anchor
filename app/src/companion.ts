import { call } from "./api";
export type PetPackage = { id:string; name:string; source:string; version:number; columns:number; rows:number; claude_layout:boolean; current?:boolean };
export type PetInfo = { pet:PetPackage|null; pets:PetPackage[]; size?:number };
export type Session = { id:string; source:string; title:string; status:string; action:string; observed:number };
export const stateRows:Record<string,number> = { idle:0,"running-right":1,"running-left":2,waving:3,jumping:4,failed:5,waiting:6,running:7,review:8 };
export type Sheet = { image:ImageBitmap; cellW:number; cellH:number; rows:Record<string,number>; frames:Record<string,number[]>; width:number; height:number };
export async function loadSheet(pet:PetPackage,height=72):Promise<Sheet> {
 const bytes=await call<ArrayBuffer|number[]>("pet_sheet",{id:pet.id});
 const buffer=bytes instanceof ArrayBuffer?bytes:new Uint8Array(bytes).buffer;
 const image=await createImageBitmap(new Blob([buffer]));
 const columns=pet.columns||8, rows=pet.rows||(pet.version===2?11:9);
 if(image.width%columns || image.height%rows){image.close();throw new Error("Invalid sprite grid");}
 const cellW=image.width/columns,cellH=image.height/rows;
 const probe=new OffscreenCanvas(cellW,cellH).getContext("2d",{willReadFrequently:true})!;
 const mapping=rows===1?[0,0,0,0,0,0,0,0,0]:pet.claude_layout?[0,2,2,1,5,3,4,2,4]:[0,1,2,3,4,5,6,7,8];
 const frames:Record<string,number[]>={},indices:Record<string,number>={};
 for(const [state,canonical] of Object.entries(stateRows)){
  const row=mapping[canonical];indices[state]=row;frames[state]=[];
  for(let column=0;column<columns;column++){
   probe.clearRect(0,0,cellW,cellH);probe.drawImage(image,column*cellW,row*cellH,cellW,cellH,0,0,cellW,cellH);
   const pixels=probe.getImageData(0,0,cellW,cellH).data;
   for(let i=3;i<pixels.length;i+=4){if(pixels[i]>0){frames[state].push(column);break;}}
  }
 }
 if(!frames.idle.length){image.close();throw new Error("No visible idle frames");}
 return {image,cellW,cellH,rows:indices,frames,width:Math.min(192,Math.max(1,Math.round(cellW/cellH*height))),height};
}
export function drawFrame(canvas:HTMLCanvasElement,sheet:Sheet,state:string,index:number){
 const key=sheet.frames[state]?.length?state:"idle",frames=sheet.frames[key];
 const context=canvas.getContext("2d")!;
 context.clearRect(0,0,canvas.width,canvas.height);
 context.drawImage(sheet.image,frames[index%frames.length]*sheet.cellW,sheet.rows[key]*sheet.cellH,sheet.cellW,sheet.cellH,0,0,canvas.width,canvas.height);
}
export function statusLabel(status:string){return ({running:"Working",waiting:"Needs input",error:"Failed",idle:"Done"} as Record<string,string>)[status]??"Unavailable";}

export function frameDuration(state:string,index:number,count:number):number {
 if(state==="idle")return [280,110,110,140,140,320][index]??160;
 const last=index+1===count;
 if(["running","running-right","running-left"].includes(state))return last?220:120;
 if(state==="waiting")return last?260:150;
 if(state==="review")return last?280:150;
 if(state==="failed")return last?240:140;
 return last?280:140;
}
export function animationLabel(state:string):string {
 return ({idle:"Idle",running:"Working",waiting:"Needs input",review:"Reviewing",jumping:"Task complete",failed:"Failed",waving:"Ready","running-right":"Moving","running-left":"Moving"} as Record<string,string>)[state]??"Idle";
}

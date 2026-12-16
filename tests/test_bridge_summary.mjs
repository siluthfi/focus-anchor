import assert from 'node:assert/strict';
import plugin from '../bb-plugin-focus-anchor/server.ts';
const events=new Map(), writes=[];
const config={hostName:'EVA-02',statePath:'/tmp/bridge.json'};
plugin({
 settings:{define:()=>({get:async()=>config,onChange:()=>{}})},
 events:{on:(name,handler)=>events.set(name,handler)},
 sdk:{threads:{list:async()=>[],listRunning:async()=>[]},hosts:{list:async()=>[{id:'eva',name:'EVA-02',status:'connected'}]},files:{write:async input=>writes.push(input)}},
 server:{loopbackBaseUrl:'http://127.0.0.1:1'},http:{route:()=>{}},log:{warn:message=>{throw new Error(message)}}
});
await new Promise(setImmediate);
events.get('thread.idle')({thread:{id:'thr_example',title:'Fix timer'},lastAssistantText:'Saved\n  the timer fix. '+ 'x'.repeat(300)});
await new Promise(setImmediate);
const published=JSON.parse(writes.at(-1).content);
assert.equal(writes.at(-1).path,config.statePath);
assert.equal(published.recentFinished[0].lastAction.length,240);
assert.match(published.recentFinished[0].lastAction,/^Saved the timer fix\./);
events.get('thread.active')({thread:{id:'thr_example',title:'Fix timer'}});
await new Promise(setImmediate);
assert.equal(JSON.parse(writes.at(-1).content).active[0].lastAction,undefined);
console.log('Bridge settings, summary bounds, and restart transition passed');
events.get('thread.archived')({thread:{id:'thr_example',title:'Fix timer'}});
await new Promise(setImmediate);
const archived=JSON.parse(writes.at(-1).content);
assert.equal(archived.active.length,0);
assert.equal(archived.recentThreads.some(thread=>thread.id==='thr_example'),false);
console.log('Archived running threads are removed from snapshots');
// A lifecycle event arriving while initial SDK snapshots load must win.
let resolveRunning, resolveRecent;
const raceEvents=new Map(), raceWrites=[];
plugin({
 settings:{define:()=>({get:async()=>config,onChange:()=>{}})},
 events:{on:(name,handler)=>raceEvents.set(name,handler)},
 sdk:{threads:{list:()=>new Promise(resolve=>{resolveRecent=resolve}),listRunning:()=>new Promise(resolve=>{resolveRunning=resolve})},hosts:{list:async()=>[{id:'eva',name:'EVA-02',status:'connected'}]},files:{write:async input=>raceWrites.push(input)}},
 http:{route:()=>{}},log:{warn:message=>{throw new Error(message)}}
});
await new Promise(setImmediate);
raceEvents.get('thread.idle')({thread:{id:'thr_race',title:'Finished'},lastAssistantText:'Done'});
resolveRunning([{id:'thr_race',title:'Old running snapshot'}]);
await new Promise(setImmediate);
resolveRecent([{id:'thr_race',title:'Old running snapshot',status:'active'}]);
await new Promise(setImmediate);
const raced=JSON.parse(raceWrites.at(-1).content);
assert.equal(raced.active.length,0);
assert.equal(raced.recentThreads[0].status,'idle');
assert.equal(raced.recentThreads[0].lastAction,'Done');
console.log('Lifecycle events win over stale initial snapshots');

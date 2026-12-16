// In-browser stand-in for the Rust backend, used by `vite dev` previews and screenshots only.
// Loaded lazily, so it never ships in the desktop bundle's startup path.

import strings from "./mock-strings.json";
import defaultSheet from "../src-tauri/icons/64x64.png";
import claudeSheet from "../src-tauri/core/tests/fixtures/claude-pet.png";
import type { HudView, Task, TaskCard } from "./api";

const params = new URLSearchParams(location.hash.split("?")[1] ?? "");
const lang = (params.get("lang") ?? "en") as "en" | "id";
const state = params.get("state") ?? "running";
let companionMode="focus";
let activityAnimation="1";
let avatarEnabled=true;
let focusRunning=true;

const now = new Date();
const iso = (d: Date) => d.toISOString().slice(0, 19);
const ago = (min: number) => iso(new Date(now.getTime() - min * 60000));

function task(id: number, title: string, extra: Partial<Task> = {}): Task {
  return {
    id, title, description: "", kind: "support", next_step: "", bucket: "today", position: id * 10, due_time: "", scheduled_date:iso(now).slice(0,10),
    last_work_window_id: 1, last_work_window_title: "", created_at: ago(600), completed_at: null,
    done_problem: "", done_solution: "", done_action: "", ...extra,
  };
}
const card = (t: Task, extra: Partial<TaskCard> = {}): TaskCard => ({ ...t, subtasks: [], links: [], ...extra });

const ID = lang === "id";
const today: TaskCard[] = [
  card(
    task(1, ID ? "Upgrade jurnal OJS ke 3.4" : "Upgrade the OJS journal to 3.4", {
      kind: "major",
      next_step: ID ? "Cek log error migrasi tabel submission_files" : "Check the migration error log for submission_files",
      description: ID ? "Staging dulu, lalu produksi malam ini." : "Staging first, then production tonight.",
    }),
    {
      subtasks: [
        { id: 1, task_id: 1, title: ID ? "Backup database" : "Back up the database", is_done: true },
        { id: 2, task_id: 1, title: ID ? "Jalankan upgrade.php di staging" : "Run upgrade.php on staging", is_done: false },
      ],
      links: [{ id: 1, task_id: 1, thread_id: "thr_abc123", thread_title: "OJS 3.4 upgrade" }],
    },
  ),
  card(task(2, ID ? "Balas tiket SSL klien" : "Reply to the client's SSL ticket", { due_time: "14:00" })),
  card(task(3, ID ? "Review PR plugin pembayaran" : "Review the payment plugin PR", { kind: "major" })),
  card(task(4, ID ? "Rapikan catatan rapat" : "Tidy up the meeting notes")),
];
const inbox: TaskCard[] = [card(task(5, ID ? "Ide: ekspor laporan bulanan" : "Idea: monthly report export", { bucket: "inbox" }))];
const done: TaskCard[] = [
  card(
    task(6, ID ? "Perbaiki cache Blazing" : "Fix the Blazing cache error", {
      bucket: "done", completed_at: ago(45),
      done_problem: ID ? "File cache korup saat tulis bersamaan" : "Cache file corrupted on concurrent writes",
      done_solution: ID ? "Tulis atomik dengan rename" : "Atomic write with rename",
    }),
  ),
  card(task(7, ID ? "Health check server A" : "Health check server A", { bucket: "done", completed_at: ago(130), kind: "major" })),
];

function hud(): HudView {
  const tone = state === "chat" ? "chat" : state === "fun" ? "fun" : state === "paused" ? "paused" : "running";
  return {
    task: state === "empty" ? null : today[0],
    progress_task:null,
    depth: state === "empty" ? 0 : 1,
    subtasks: state === "empty" ? [] : today[0].subtasks,
    links: state === "empty" ? [] : today[0].links,
    timer: tone === "chat" ? `CHAT 01:12` : tone === "fun" ? (ID ? "HIBURAN 00:08" : "DISTRACTION 00:08") : "17:42",
    focus_timer: "17:42",
    guard_status: !focusRunning || companionMode === "tasks" || tone === "paused" ? "Guard paused" : tone === "chat" ? "Chat · 01:12 left" : tone === "fun" ? "Distraction · 00:08 left" : "Guard active",
    tone,
    progress: 0.29,
    banner: params.get("banner") ?? "",
    pet_animation: focusRunning&&companionMode!=="tasks"?"running":"idle",
    companion_mode: companionMode,
    focus_running: focusRunning && companionMode!=="tasks" && tone !== "paused" && state !== "empty",
    can_return: true,
    compact: params.get("compact") === "1",
    pet_visible: true,
  };
}

const catalog = [
 {id:"default",name:"Anchor",source:"Default",version:1,columns:1,rows:1,claude_layout:false},
 {id:"codex:fixture",name:"Codex fixture",source:"Codex",version:1,columns:9,rows:8,claude_layout:true},
 {id:"claude:fixture",name:"Claude fixture",source:"Claude",version:1,columns:9,rows:8,claude_layout:true},
];
let selectedPet=params.get("pet")==="none"?"none":"default";
const sessions=[
 {id:"thr_abc123",source:"BB",title:"OJS 3.4 upgrade",status:"running",action:"Checking migration results",observed:Date.now()/1000},
 {id:"codex:fixture",source:"Codex",title:"Review payment callback",status:"waiting",action:"Needs approval",observed:Date.now()/1000},
 {id:"claude:fixture",source:"Claude",title:"Update desktop layout",status:"idle",action:"Updated activity tray",observed:Date.now()/1000},
];
const listeners: Record<string, ((p: unknown) => void)[]> = {};
export function listen(event: string, handler: (p: unknown) => void) {
  (listeners[event] ??= []).push(handler);
  return () => {};
}

export async function invoke(cmd: string, args: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case "boot":
      return { lang, strings: strings[lang], version: "0.3.0", settings: {} };
    case "hud_view":
      return hud();
    case "active_task":
      return state === "empty" ? null : today[0];
    case "task_images": return [];
    case "get_task":
      return [...today, ...inbox, ...done].find((t) => t.id === args.id) ?? today[0];
    case "queue_view":
      return { today, inbox, max_active: 3, done_today: 2 };
    case "done_view":
      return { groups: [{ day: done[0].completed_at!.slice(0, 10), tasks: done }], count: done.length };
    case "bb_threads":
      return [
        { id: "thr_abc123", title: "OJS 3.4 upgrade", status: "active", updated_at: "" },
        { id: "thr_def456", title: "Payment plugin callback", status: "idle", updated_at: "" },
        { id: "thr_ghi789", title: "Server health dashboard", status: "error", updated_at: "" },
      ];
    case "save_settings": { const values=args.values as Record<string,string>; if(values.pet_enabled!==undefined)avatarEnabled=values.pet_enabled==="1"; if(values.activity_animation!==undefined)activityAnimation=values.activity_animation;if(values.companion_mode){companionMode=values.companion_mode;if(companionMode==="tasks")focusRunning=false;}(listeners["fa://changed"]??[]).forEach(handler=>handler(null));(listeners["fa://hud"]??[]).forEach(handler=>handler(hud()));return null; }
    case "settings_view":
      return {
        settings: {
          activity_animation:activityAnimation, companion_mode: companionMode, timebox_minutes: "25", max_active_today: "3", guard_enabled: "1", chat_detour_seconds: "120",
          entertainment_detour_seconds: "20", chat_keywords: "discord,whatsapp,web.whatsapp,telegram,slack",
          entertainment_keywords: "youtube,tiktok,instagram,twitter,x.com,reddit", pet_enabled: avatarEnabled?"1":"0",
          bb_monitor_enabled: "1", pet_id: "blob", language: "auto", capture_hotkey: "Ctrl+Alt+T", autostart: "0",
        },
        pets: [{ id: "blob", name: "Blob" }],
        pets_dir: "C:\\Users\\you\\.codex\\pets",
        version: "0.3.0",
        windows: true,
      };
    case "calendar_view": return {date:args.date,counts:{[String(args.date)]:today.length},tasks:today};
    case "activity_sessions": return sessions;
    case "pet_init": return {pet:avatarEnabled?(catalog.find(p=>p.id===selectedPet)??null):null,pets:catalog.map(p=>({...p,current:p.id===selectedPet})),size:72};
    case "pet_sheet": return fetch(args.id==="default"?defaultSheet:claudeSheet).then(response=>response.arrayBuffer());
    case "select_pet": selectedPet=String(args.id); return undefined;
    case "import_pet": return "default";
    case "setup_claude_hooks": return true;
    case "copy_markdown":
      return strings[lang]["queue.copied"];
    case "export_markdown":
      return strings[lang]["queue.exported"].replace("{path}", "C:\\Users\\you\\AppData\\Local\\focus-anchor\\reports\\week.md");
    case "link_thread":
      return { status: "linked", title: "OJS 3.4 upgrade", id: "thr_abc123" };
    case "check_update":
      return null;
    default:
      return undefined;
  }
}

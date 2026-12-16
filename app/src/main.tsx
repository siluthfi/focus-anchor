import { render } from "solid-js/web";
import { Dynamic } from "solid-js/web";
import type { Component } from "solid-js";
import "./styles.css";
import { IN_TAURI, bootInfo, call, on } from "./api";
import { setStrings } from "./i18n";
import Hud from "./views/Hud";
import Queue from "./views/Queue";
import Capture from "./views/Capture";
import { Step, Timebox, Notes, EditTask, TaskDetails } from "./views/Dialogs";
import { Subtasks, Threads } from "./views/Lists";
import Overlay from "./views/Overlay";
import Pet from "./views/Pet";
import Activity from "./views/Activity";
import Calendar from "./views/Calendar";

const VIEWS: Record<string, Component<{ params: Record<string, string> }>> = {
  hud: Hud,
  queue: Queue,
  capture: Capture,
  step: Step,
  timebox: Timebox,
  notes: Notes,
  edit: EditTask,
  details: TaskDetails,
  subtasks: Subtasks,
  threads: Threads,
  overlay: Overlay,
  pet: Pet,
  pets: Queue,
  activity: Activity,
  calendar: Calendar,
};

async function start() {
  const boot = await call<{ lang: string; strings: Record<string, string> }>("boot");
  setStrings(boot.strings, boot.lang);
  const { view, params } = bootInfo();
  if (view === "queue") document.body.classList.add("page");
  else if (!IN_TAURI) Object.assign(document.body.style, { background: "#3a3d42", padding: "24px", overflow: "visible" });
  // A language change re-renders every window with the new strings.
  void on("fa://lang", () => location.reload());
  const root = document.getElementById("root")!;
  render(() => <Dynamic component={VIEWS[view] ?? Hud} params={params} />, root);
}

void start();

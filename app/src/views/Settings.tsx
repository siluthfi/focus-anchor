import { Show, createResource, createSignal, type JSX } from "solid-js";
import { call } from "../api";
import { t } from "../i18n";
import { Btn, NAVIGATION_SHORTCUTS } from "../ui";

type SettingsView = {
  settings: Record<string, string>;
  pets: { id: string; name: string }[];
  pets_dir: string;
  version: string;
  windows: boolean;
};

export default function Settings() {
  const [view,{refetch}] = createResource(() => call<SettingsView>("settings_view"));
  const [draft, setDraft] = createSignal<Record<string, string>>({});
  const [status, setStatus] = createSignal("");
  const [update, setUpdate] = createSignal<{ text: string; version?: string } | null>(null);

  const get = (k: string) => draft()[k] ?? view()?.settings[k] ?? "";
  const set = (k: string, v: string) => {
    setDraft({ ...draft(), [k]: v });
    setStatus("");
  };
  const flag = (k: string) => ["1", "true", "yes", "on"].includes(get(k).toLowerCase());

  const save = async () => {
    const values = { ...draft() };
    for (const k of ["timebox_minutes", "max_active_today", "chat_detour_seconds", "entertainment_detour_seconds"]) {
      if (k in values) values[k] = String(Math.max(1, Math.round(Number(values[k]) || 1)));
    }
    await call("save_settings", { values });
    setDraft({});
    setStatus(t("settings.saved"));
  };

  const checkUpdate = async () => {
    try {
      const version = await call<string | null>("check_update");
      setUpdate(version ? { text: t("update.available", { v: version }), version } : { text: t("update.none") });
    } catch (e) {
      setUpdate({ text: t("update.failed", { err: String(e) }) });
    }
  };

  const Section = (p: { title: string; children: JSX.Element }) => (
    <>
      <h2 class="heading" style={{ "padding-top": "12px" }}>{p.title}</h2>
      <div class="form">{p.children}</div>
    </>
  );
  const Num = (p: { k: string; unit?: string; max: number }) => (
    <div class="row">
      <input class="input num" type="number" min="1" max={p.max} value={get(p.k)} onInput={(e) => set(p.k, e.currentTarget.value)} />
      <Show when={p.unit}>
        <span class="muted">{t(p.unit!).trim()}</span>
      </Show>
    </div>
  );
  const Check = (p: { k: string; label: string }) => (
    <label class="check full">
      <input type="checkbox" checked={flag(p.k)} onChange={(e) => set(p.k, e.currentTarget.checked ? "1" : "0")} />
      <span>{p.label}</span>
    </label>
  );
  const Text = (p: { k: string; placeholder?: string; narrow?: boolean }) => (
    <input
      class="input"
      style={p.narrow ? { width: "224px" } : undefined}
      placeholder={p.placeholder}
      value={get(p.k)}
      onInput={(e) => set(p.k, e.currentTarget.value)}
    />
  );

  return (
    <div class="scroll grow col" style={{ gap: "12px", "padding-right": "8px", "padding-bottom": "20px" }}>
      <Show when={view()}>
        <Section title="Companion">
          <label class="k" for="companion-mode">Mode</label>
          <div class="col">
            <select id="companion-mode" class="select" value={get("companion_mode")||"focus"} onChange={async event=>{await call("save_settings",{values:{companion_mode:event.currentTarget.value}});await refetch();setStatus("Mode updated");}}>
              <option value="focus">Focus timer</option><option value="tasks">Task list</option>
            </select>
            <span class="faint">Focus timer for timed work; Task list for tasks without a timer. Applies immediately.</span>
          </div>
        </Section>
        <label class="check full"><input type="checkbox" checked={get("activity_animation")!=="0"} onChange={event=>set("activity_animation",event.currentTarget.checked?"1":"0")}/><span>Animate working indicator</span></label>
        <span class="faint">Respects reduced motion. Turn off for a static working marker.</span>
        <Show when={get("companion_mode")!=="tasks"}>
        <Section title={t("settings.section_focus")}>
          <label class="k">{t("settings.timebox")}</label>
          <Num k="timebox_minutes" unit="unit.minutes" max={240} />
          <label class="k">{t("settings.max_active")}</label>
          <Num k="max_active_today" max={20} />
        </Section>

        <Section title={t("settings.section_guard")}>
          <Check k="guard_enabled" label={t("settings.guard_enabled")} />
          <label class="k">{t("settings.chat_sec")}</label>
          <Num k="chat_detour_seconds" unit="unit.seconds" max={3600} />
          <label class="k">{t("settings.ent_sec")}</label>
          <Num k="entertainment_detour_seconds" unit="unit.seconds" max={3600} />
          <label class="k">{t("settings.chat_kw")}</label>
          <Text k="chat_keywords" />
          <label class="k">{t("settings.ent_kw")}</label>
          <Text k="entertainment_keywords" />
          <span />
          <span class="faint">{t("settings.kw_hint")}</span>
        </Section>

        </Show>
        <Section title="Panel">
          <label class="k" for="panel-width">Panel width</label><div class="col"><input id="panel-width" class="input num" type="number" min="280" max="440" step="20" value={get("companion_width")||"320"} onChange={async event=>{const width=String(Math.max(280,Math.min(440,Number(event.currentTarget.value)||320)));await call("save_settings",{values:{companion_width:width}});await refetch();setStatus("Panel width updated");}}/><span class="faint">280–440 pixels. Changes apply immediately.</span></div>
        </Section>
        <Section title="Keyboard shortcuts"><span class="faint full">While Anchor is focused</span>{NAVIGATION_SHORTCUTS.map(([key,action])=><><span class="k">{action}</span><kbd>{key}</kbd></>)}</Section>
        <Section title="Activity">
          <Check k="bb_monitor_enabled" label={t("settings.bb_enabled")} />
          <div class="full"><Btn label="Connect Claude" variant="ghost" onClick={()=>void call<boolean>("setup_claude_hooks").then(connected=>{if(connected)setStatus("Claude connected. Start a new session to see activity.");}).catch(error=>setStatus(String(error)))}/></div>
        </Section>

        <Section title={t("settings.section_general")}>
          <label class="k">{t("settings.language")}</label>
          <select class="select" value={get("language") || "auto"} onChange={(e) => set("language", e.currentTarget.value)} style={{ "justify-self": "start" }}>
            <option value="auto">{t("settings.lang_auto")}</option>
            <option value="en">English</option>
            <option value="id">Bahasa Indonesia</option>
          </select>
          <Show when={view()!.windows}>
            <label class="k">{t("settings.hotkey")}</label>
            <Text k="capture_hotkey" placeholder="Ctrl+Alt+T" narrow />
            <span />
            <span class="faint">{t("settings.hotkey_hint")}</span>
            <Check k="autostart" label="Open Anchor at login" />
          </Show>
        </Section>

        <div class="row" style={{ "padding-top": "8px" }}>
          <Btn variant="primary" icon="check" label={t("settings.save")} onClick={() => void save()} />
          <span class="status">{status()}</span>
        </div>

        <Section title={t("settings.section_app")}>
          <span class="muted">{t("settings.version", { v: view()!.version })}</span>
          <div class="row">
            <Btn icon="download" label={t("settings.check_update")} onClick={() => void checkUpdate()} />
            <Show when={update()?.version}>
              <Btn
                variant="primary"
                label={t("update.install")}
                onClick={() => {
                  setUpdate({ text: t("update.installing") });
                  void call("install_update").catch((e) => setUpdate({ text: t("update.failed", { err: String(e) }) }));
                }}
              />
            </Show>
          </div>
          <Show when={update()}>
            <span />
            <span class="status wrap">{update()!.text}</span>
          </Show>
        </Section>
      </Show>
    </div>
  );
}

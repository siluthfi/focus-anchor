type ThreadDTO = {
  id: string;
  title?: string | null;
  status?: string;
  updatedAt?: number | string | null;
};

type PublishedThread = {
  lastAction?: string;
  id: string;
  title: string;
  status: "active" | "idle" | "error";
  updatedAt: number;
};

// Configure via environment variables on the BB server host:
//   FOCUS_ANCHOR_HOST_NAME  — connected BB machine name (defaults to first connected host)
//   FOCUS_ANCHOR_STATE_PATH — destination JSON path on that machine
const TARGET_HOST_NAME = (process.env.FOCUS_ANCHOR_HOST_NAME ?? "").trim().toLowerCase();
const TARGET_PATH =
  (process.env.FOCUS_ANCHOR_STATE_PATH ?? "").trim() ||
  `${(process.env.HOME ?? process.env.USERPROFILE ?? "/tmp").replace(/\\/g, "/")}/.cache/focus-anchor-bb.json`;
const MAX_RECENT = 8;

function toPublished(thread: ThreadDTO, status: "active" | "idle" | "error", lastAction?: string | null): PublishedThread {
  const title = (thread.title ?? "").trim() || `Thread ${thread.id.slice(0, 10)}`;
  const rawTs = typeof thread.updatedAt === "number" ? thread.updatedAt : Date.now();
  return {
    id: thread.id,
    title,
    status,
    updatedAt: rawTs,
    ...(lastAction ? { lastAction: lastAction.replace(/\s+/g, " ").trim().slice(0, 240) } : {}),
  };
}

export default function focusAnchorBridge(bb: any) {
  const settings = bb.settings.define({
    hostName: { type: "string", label: "Target host name", default: TARGET_HOST_NAME },
    statePath: { type: "string", label: "Bridge file path on target host", default: TARGET_PATH },
  });
  const activeMap = new Map<string, PublishedThread>();
  const recentFinished: PublishedThread[] = [];
  const recentErrored: PublishedThread[] = [];
  let recentThreads: PublishedThread[] = [];
  let cachedHostId: string | null = null;
  let writeChain = Promise.resolve();
  let seeding = true;
  const initialEvents = new Set<string>();

  async function refreshRecentThreads() {
    try {
      const list = (await bb.sdk.threads.list?.({ limit: 100 })) ?? [];
      const loaded = list
        .filter((t: any) => t?.id && !t?.archivedAt)
        .map((t: any) => {
          const st =
            t.status === "active"
              ? "active"
              : t.status === "error"
                ? "error"
                : "idle";
          return toPublished(t, st);
        })
        .sort((a: PublishedThread, b: PublishedThread) => b.updatedAt - a.updatedAt)
        .slice(0, 100);
      const seen = new Set(recentThreads.map((thread) => thread.id));
      recentThreads = [...recentThreads, ...loaded.filter((thread: PublishedThread) => !seen.has(thread.id) && !initialEvents.has(thread.id))].slice(0, 100);
    } catch (err) {
      bb.log?.warn?.(`focus-anchor-bridge recentThreads refresh failed: ${String(err)}`);
    }
  }

  function pushRecent(list: PublishedThread[], item: PublishedThread) {
    const idx = list.findIndex((t) => t.id === item.id);
    if (idx >= 0) list.splice(idx, 1);
    list.unshift(item);
    if (list.length > MAX_RECENT) list.length = MAX_RECENT;
  }

  function removeRecent(list: PublishedThread[], id: string) {
    const idx = list.findIndex((t) => t.id === id);
    if (idx >= 0) list.splice(idx, 1);
  }

  async function resolveTargetHostId(): Promise<string | null> {
    if (cachedHostId) return cachedHostId;
    try {
      const hosts = (await bb.sdk.hosts.list?.()) ?? [];
      const connected = hosts.filter((h: any) => h?.status === "connected" && h?.id);
      const { hostName } = await settings.get();
      const target = hostName.trim().toLowerCase();
      const match = target
        ? connected.find((h: any) => String(h.name ?? "").toLowerCase() === target)
        : connected[0];
      if (match?.id) {
        cachedHostId = String(match.id);
        return cachedHostId;
      }
    } catch (err) {
      bb.log?.warn?.(`focus-anchor-bridge hosts.list failed: ${String(err)}`);
    }
    return null;
  }

  function flush() {
    let loopbackBaseUrl: string | null = null;
    try {
      loopbackBaseUrl = bb.server?.loopbackBaseUrl ?? null;
    } catch {
      loopbackBaseUrl = null;
    }
    const payload = JSON.stringify(
      {
        version: 1,
        updatedAt: Date.now(),
        loopbackBaseUrl,
        active: Array.from(activeMap.values()),
        recentFinished: recentFinished.slice(0, MAX_RECENT),
        recentErrored: recentErrored.slice(0, MAX_RECENT),
        recentThreads,
      },
      null,
      2,
    );

    writeChain = writeChain
      .then(async () => {
        const hostId = await resolveTargetHostId();
        if (!hostId) return;
        const { statePath } = await settings.get();
        await bb.sdk.files.write({
          hostId,
          path: statePath,
          content: payload,
        });
      })
      .catch((err) => {
        cachedHostId = null;
        bb.log?.warn?.(`focus-anchor-bridge write failed: ${String(err)}`);
      });
  }

  settings.onChange(() => { cachedHostId = null; flush(); });

  bb.events.on("thread.active", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    if (seeding) initialEvents.add(thread.id);
    const pub = toPublished(thread, "active");
    activeMap.set(thread.id, pub);
    removeRecent(recentFinished, thread.id);
    removeRecent(recentErrored, thread.id);
    recentThreads = [pub, ...recentThreads.filter((t) => t.id !== pub.id)].slice(0, 100);
    flush();
  });

  bb.events.on("thread.idle", ({ thread, lastAssistantText }: { thread: ThreadDTO; lastAssistantText?: string | null }) => {
    if (!thread?.id) return;
    if (seeding) initialEvents.add(thread.id);
    const wasActive = activeMap.delete(thread.id);
    const pub = toPublished(thread, "idle", lastAssistantText);
    if (wasActive || thread.title) {
      pushRecent(recentFinished, pub);
    }
    recentThreads = [pub, ...recentThreads.filter((t) => t.id !== pub.id)].slice(0, 100);
    flush();
  });

  bb.events.on("thread.failed", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    if (seeding) initialEvents.add(thread.id);
    activeMap.delete(thread.id);
    const pub = toPublished(thread, "error");
    pushRecent(recentErrored, pub);
    recentThreads = [pub, ...recentThreads.filter((t) => t.id !== pub.id)].slice(0, 100);
    flush();
  });

  bb.events.on("thread.archived", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    if (seeding) initialEvents.add(thread.id);
    activeMap.delete(thread.id);
    recentThreads = recentThreads.filter((item) => item.id !== thread.id);
    removeRecent(recentFinished, thread.id);
    removeRecent(recentErrored, thread.id);
    flush();
  });

  bb.events.on("thread.deleted", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    if (seeding) initialEvents.add(thread.id);
    activeMap.delete(thread.id);
    recentThreads = recentThreads.filter((item) => item.id !== thread.id);
    removeRecent(recentFinished, thread.id);
    removeRecent(recentErrored, thread.id);
    flush();
  });

  bb.http.route(
    "POST",
    "/open",
    async (c: any) => {
      try {
        const body = await c.req.json();
        const threadId = typeof body?.threadId === "string" ? body.threadId.trim() : "";
        if (!/^thr_[a-zA-Z0-9_-]+$/.test(threadId)) {
          return c.json({ ok: false, error: "invalid_thread_id" }, 400);
        }
        const result = await bb.sdk.threads.open({ threadId, split: "replace", file: null });
        return c.json({ ok: true, threadId, delivered: result?.delivered ?? 0 });
      } catch (err) {
        return c.json({ ok: false, error: String(err) }, 500);
      }
    },
    { auth: "token" },
  );

  bb.http.route(
    "POST",
    "/resolve",
    async (c: any) => {
      try {
        const body = await c.req.json();
        const rawIds: unknown[] = Array.isArray(body?.threadIds) ? body.threadIds : [];
        const ids = rawIds
          .filter((x): x is string => typeof x === "string" && /^thr_[a-zA-Z0-9_-]+$/.test(x.trim()))
          .map((x) => x.trim())
          .slice(0, 50);
        if (ids.length === 0) {
          return c.json({ ok: true, threads: [] });
        }
        const found: PublishedThread[] = [];
        for (const tid of ids) {
          try {
            const full = await bb.sdk.threads.get?.({ threadId: tid });
            if (full?.id) {
              const st =
                full.status === "active"
                  ? "active"
                  : full.status === "error"
                    ? "error"
                    : "idle";
              found.push(toPublished(full, st));
            }
          } catch {
            // Skip unknown/deleted thread IDs
          }
        }
        return c.json({ ok: true, threads: found });
      } catch (err) {
        return c.json({ ok: false, error: String(err) }, 500);
      }
    },
    { auth: "token" },
  );

  void (async () => {
    try {
      const running = (await bb.sdk.threads.listRunning?.()) ?? [];
      for (const entry of running) {
        const tid = entry?.id ?? entry?.threadId;
        if (!tid || activeMap.has(tid) || initialEvents.has(tid)) continue;
        let full: ThreadDTO = entry;
        if (!entry?.title) {
          try {
            full = (await bb.sdk.threads.get?.({ threadId: tid })) ?? entry;
          } catch {
            full = entry;
          }
        }
        if (!initialEvents.has(tid)) activeMap.set(tid, toPublished({ ...full, id: tid }, "active"));
      }
      await refreshRecentThreads();
      flush();
    } catch (err) {
      bb.log?.warn?.(`focus-anchor-bridge initial seed failed: ${String(err)}`);
    } finally {
      seeding = false;
      initialEvents.clear();
    }
  })();

  // Refresh freshness without polling threads; lifecycle events own the actual state.
  bb.background?.service?.("heartbeat", {
    async start(signal: AbortSignal) {
      while (!signal.aborted) {
        flush();
        await new Promise<void>((resolve) => {
          const finish = () => { clearTimeout(timer); signal.removeEventListener("abort", finish); resolve(); };
          const timer = setTimeout(finish, 30_000);
          signal.addEventListener("abort", finish, { once: true });
          if (signal.aborted) finish();
        });
      }
    },
  });

  return {
    dispose() {},
  };
}

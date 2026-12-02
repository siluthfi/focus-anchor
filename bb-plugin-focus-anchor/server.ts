type ThreadDTO = {
  id: string;
  title?: string | null;
  status?: string;
  updatedAt?: number | string | null;
};

type PublishedThread = {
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
  `${process.env.HOME ?? "/tmp"}/.cache/focus-anchor-bb.json`;
const MAX_RECENT = 8;

function toPublished(thread: ThreadDTO, status: "active" | "idle" | "error"): PublishedThread {
  const title = (thread.title ?? "").trim() || `Thread ${thread.id.slice(0, 10)}`;
  const rawTs = typeof thread.updatedAt === "number" ? thread.updatedAt : Date.now();
  return {
    id: thread.id,
    title,
    status,
    updatedAt: rawTs,
  };
}

export default function focusAnchorBridge(bb: any) {
  const activeMap = new Map<string, PublishedThread>();
  const recentFinished: PublishedThread[] = [];
  const recentErrored: PublishedThread[] = [];
  let recentThreads: PublishedThread[] = [];
  let cachedHostId: string | null = null;
  let writeChain = Promise.resolve();

  async function refreshRecentThreads() {
    try {
      const list = (await bb.sdk.threads.list?.({ limit: 25 })) ?? [];
      recentThreads = list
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
        .slice(0, 25);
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
      const match = TARGET_HOST_NAME
        ? connected.find((h: any) => String(h.name ?? "").toLowerCase() === TARGET_HOST_NAME)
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
        await bb.sdk.files.write({
          hostId,
          path: TARGET_PATH,
          content: payload,
        });
      })
      .catch((err) => {
        cachedHostId = null;
        bb.log?.warn?.(`focus-anchor-bridge write failed: ${String(err)}`);
      });
  }

  bb.events.on("thread.active", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    const pub = toPublished(thread, "active");
    activeMap.set(thread.id, pub);
    removeRecent(recentFinished, thread.id);
    removeRecent(recentErrored, thread.id);
    recentThreads = [pub, ...recentThreads.filter((t) => t.id !== pub.id)].slice(0, 25);
    flush();
  });

  bb.events.on("thread.idle", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    const wasActive = activeMap.delete(thread.id);
    const pub = toPublished(thread, "idle");
    if (wasActive || thread.title) {
      pushRecent(recentFinished, pub);
    }
    recentThreads = [pub, ...recentThreads.filter((t) => t.id !== pub.id)].slice(0, 25);
    flush();
  });

  bb.events.on("thread.failed", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    activeMap.delete(thread.id);
    const pub = toPublished(thread, "error");
    pushRecent(recentErrored, pub);
    recentThreads = [pub, ...recentThreads.filter((t) => t.id !== pub.id)].slice(0, 25);
    flush();
  });

  bb.events.on("thread.archived", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    activeMap.delete(thread.id);
    removeRecent(recentFinished, thread.id);
    removeRecent(recentErrored, thread.id);
    flush();
  });

  bb.events.on("thread.deleted", ({ thread }: { thread: ThreadDTO }) => {
    if (!thread?.id) return;
    activeMap.delete(thread.id);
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

  void (async () => {
    try {
      const running = (await bb.sdk.threads.listRunning?.()) ?? [];
      for (const entry of running) {
        const tid = entry?.id ?? entry?.threadId;
        if (!tid || activeMap.has(tid)) continue;
        let full: ThreadDTO = entry;
        if (!entry?.title) {
          try {
            full = (await bb.sdk.threads.get?.({ threadId: tid })) ?? entry;
          } catch {
            full = entry;
          }
        }
        activeMap.set(tid, toPublished({ ...full, id: tid }, "active"));
      }
      await refreshRecentThreads();
      flush();
    } catch (err) {
      bb.log?.warn?.(`focus-anchor-bridge initial seed failed: ${String(err)}`);
    }
  })();

  return {
    dispose() {},
  };
}

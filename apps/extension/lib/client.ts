// Page-side client: talks to the background, keeps a live job map.
import type { ErrorBody, HelloResponse, JobListResponse, JobSnapshot, ListScope } from "@easytools/protocol";
import { newer } from "@easytools/protocol";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { browser } from "wxt/browser";
import type { EngineStatus, ToBackground, ToPage } from "./messages";

export class EngineError extends Error {
  constructor(public body: ErrorBody) {
    super(body.message);
  }
}

type Listener = () => void;

export const JOBS_RELOAD = "easytools:jobs-reload";

class Client {
  private port: ReturnType<typeof browser.runtime.connect> | undefined;
  private pending = new Map<string, (m: Extract<ToPage, { type: "result" }>) => void>();
  private seq = 0;
  private listeners = new Set<Listener>();
  private eventListeners = new Set<(j: JobSnapshot) => void>();
  state: { status: EngineStatus; hello?: HelloResponse; detail?: string } = { status: "idle" };

  private ensure() {
    if (this.port) return this.port;
    const port = browser.runtime.connect({ name: "page" });
    port.onMessage.addListener((raw: unknown) => {
      const m = raw as ToPage;
      if (m.type === "status") {
        this.state = { status: m.status, hello: m.hello, detail: m.detail };
        for (const l of this.listeners) l();
      } else if (m.type === "result") {
        this.pending.get(m.id)?.(m);
        this.pending.delete(m.id);
      } else if (m.type === "event" && m.message.event === "job.changed") {
        for (const l of this.eventListeners) l(m.message.data);
      }
    });
    port.onDisconnect.addListener(() => {
      this.port = undefined;
    });
    this.port = port;
    return port;
  }

  subscribe = (l: Listener) => {
    this.ensure();
    this.listeners.add(l);
    return () => {
      this.listeners.delete(l);
    };
  };

  onJob(l: (j: JobSnapshot) => void) {
    this.ensure();
    this.eventListeners.add(l);
    return () => {
      this.eventListeners.delete(l);
    };
  }

  call<T = unknown>(op: string, data?: unknown): Promise<T> {
    const port = this.ensure();
    const id = `p${++this.seq}`;
    return new Promise<T>((resolve, reject) => {
      this.pending.set(id, (m) => (m.ok ? resolve(m.data as T) : reject(new EngineError(m.error))));
      port.postMessage({ type: "call", id, op, data } satisfies ToBackground);
    });
  }

  openDashboard(hash?: string) {
    this.ensure().postMessage({ type: "openDashboard", hash } satisfies ToBackground);
  }
}

export const client = new Client();

export function useEngine() {
  return useSyncExternalStore(client.subscribe, () => client.state);
}

/**
 * Jobs of a scope: one snapshot from job.list (also after every reconnect), then
 * job.changed events merged by revision.
 */
export function useJobs(scope: ListScope, query = "") {
  const engine = useEngine();
  const [jobs, setJobs] = useState<Map<string, JobSnapshot>>(new Map());
  const [error, setError] = useState<ErrorBody>();
  const [nextCursor, setNextCursor] = useState<string>();
  const queryRef = useRef(query);
  queryRef.current = query;

  const reload = useCallback(async () => {
    try {
      const r = await client.call<JobListResponse>("job.list", { scope, limit: 50, query: queryRef.current || undefined });
      setJobs(new Map(r.items.map((j) => [j.jobId, j])));
      setNextCursor(r.nextCursor);
      setError(undefined);
    } catch (e) {
      setError(e instanceof EngineError ? e.body : undefined);
    }
  }, [scope]);

  const more = useCallback(async () => {
    if (!nextCursor) return;
    const r = await client.call<JobListResponse>("job.list", { scope, limit: 50, cursor: nextCursor, query: queryRef.current || undefined });
    setJobs((m) => {
      const n = new Map(m);
      for (const j of r.items) n.set(j.jobId, j);
      return n;
    });
    setNextCursor(r.nextCursor);
  }, [scope, nextCursor]);

  useEffect(() => {
    void reload();
  }, [reload, query]);

  useEffect(() => {
    const on = () => void reload();
    window.addEventListener(JOBS_RELOAD, on);
    return () => window.removeEventListener(JOBS_RELOAD, on);
  }, [reload]);

  // Fresh snapshot after (re)connecting.
  useEffect(() => {
    if (engine.status === "ready") void reload();
  }, [engine.status, reload]);

  useEffect(
    () =>
      client.onJob((j) =>
        setJobs((m) => {
          if (!newer(m.get(j.jobId), j)) return m;
          const n = new Map(m);
          n.set(j.jobId, j);
          return n;
        }),
      ),
    [],
  );

  return { jobs: [...jobs.values()].sort((a, b) => b.createdAt - a.createdAt), error, reload, more, hasMore: !!nextCursor };
}

export function useTheme() {
  const [theme, setTheme] = useState<"gold" | "blue">("gold");
  useEffect(() => {
    void browser.storage.local.get("theme").then((r) => {
      if (r.theme === "blue" || r.theme === "gold") setTheme(r.theme);
    });
  }, []);
  useEffect(() => {
    document.documentElement.classList.remove("theme-gold", "theme-blue");
    document.documentElement.classList.add(`theme-${theme}`);
  }, [theme]);
  const change = (t: "gold" | "blue") => {
    setTheme(t);
    void browser.storage.local.set({ theme: t });
  };
  return [theme, change] as const;
}

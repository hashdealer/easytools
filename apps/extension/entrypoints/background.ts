import {
  type ErrorBody,
  type HelloResponse,
  type Incoming,
  PROTOCOL_VERSION,
  isEvent,
  isResponse,
} from "@easytools/protocol";
import { browser } from "wxt/browser";
import { t } from "@/lib/i18n";
import type { EngineStatus, ToBackground, ToPage } from "@/lib/messages";
import { disconnectReason, hostName, isHostMissing, openPage } from "@/lib/platform";

type NativePort = ReturnType<typeof browser.runtime.connectNative>;
type PagePort = ReturnType<typeof browser.runtime.connect>;

const REQUEST_TIMEOUT_MS = 120_000;

/**
 * One Native Messaging connection shared by all extension pages. It is opened only
 * when a page asks for something (never by a timer) and closes when the engine goes
 * idle; the next action reconnects.
 */
class EngineLink {
  private port: NativePort | undefined;
  private ready: Promise<void> | undefined;
  private pending = new Map<string, { resolve: (m: Incoming) => void; timer: ReturnType<typeof setTimeout> }>();
  private seq = 0;
  private stopping = false;
  status: EngineStatus = "idle";
  hello: HelloResponse | undefined;
  detail: string | undefined;
  onStatus: (s: EngineStatus) => void = () => {};
  onEvent: (m: Extract<Incoming, { event: string }>) => void = () => {};

  private setStatus(s: EngineStatus, detail?: string) {
    this.status = s;
    this.detail = detail;
    this.onStatus(s);
  }

  private connect(): Promise<void> {
    this.stopping = false;
    this.setStatus("connecting");
    return new Promise<void>((resolve, reject) => {
      let port: NativePort;
      try {
        port = browser.runtime.connectNative(hostName);
      } catch (e) {
        this.setStatus("missing", String(e));
        reject(this.failure("ENGINE_MISSING", String(e)));
        return;
      }
      this.port = port;
      port.onMessage.addListener((m: unknown) => this.receive(m));
      port.onDisconnect.addListener(() => {
        const reason = disconnectReason(port);
        this.port = undefined;
        this.ready = undefined;
        const missing = this.status === "connecting" && isHostMissing(reason);
        // engine.stopping first → normal idle exit; anything else is an unexpected break.
        const next: EngineStatus = missing ? "missing" : this.stopping ? "sleeping" : "error";
        if (this.status !== "missing" && this.status !== "incompatible") this.setStatus(next, reason);
        for (const [id, p] of this.pending) {
          clearTimeout(p.timer);
          p.resolve({ v: 1, id, ok: false, error: this.failure(missing ? "ENGINE_MISSING" : "INTERNAL", reason ?? "disconnected") });
        }
        this.pending.clear();
        reject(this.failure(missing ? "ENGINE_MISSING" : "INTERNAL", reason ?? "disconnected"));
      });
      this.send("hello", { protocol: PROTOCOL_VERSION, extensionVersion: browser.runtime.getManifest().version }).then((r) => {
        if (r.ok) {
          this.hello = r.data as HelloResponse;
          this.setStatus("ready");
          resolve();
        } else {
          // A disconnect may already have classified the failure (e.g. host missing): keep it.
          if (r.error.code === "VERSION_INCOMPATIBLE") this.setStatus("incompatible", r.error.message);
          else if (r.error.code === "ENGINE_MISSING") this.setStatus("missing", r.error.message);
          else if (this.status === "connecting") this.setStatus("error", r.error.message);
          reject(r.error);
        }
      });
    });
  }

  private failure(code: ErrorBody["code"], message: string): ErrorBody {
    return { code, message, retryable: code !== "ENGINE_MISSING", action: code === "ENGINE_MISSING" ? "install" : "retry" };
  }

  private receive(m: unknown) {
    if (isEvent(m)) {
      if (m.event === "engine.stopping") this.stopping = true;
      this.onEvent(m);
      return;
    }
    if (!isResponse(m)) return;
    const p = this.pending.get(m.id);
    if (p) {
      clearTimeout(p.timer);
      this.pending.delete(m.id);
      p.resolve(m);
    } else if (m.id === "_host" && !m.ok) {
      // Refusal from the host itself (untrusted ID, engine could not start).
      this.setStatus(m.error.code === "ENGINE_MISSING" ? "missing" : "error", m.error.message);
    }
  }

  private send(op: string, data?: unknown): Promise<Extract<Incoming, { id: string }>> {
    const id = `b${++this.seq}`;
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        resolve({ v: 1, id, ok: false, error: this.failure("BUSY", "timeout") });
      }, REQUEST_TIMEOUT_MS);
      this.pending.set(id, { resolve: resolve as (m: Incoming) => void, timer });
      try {
        this.port?.postMessage({ v: PROTOCOL_VERSION, id, op, data: data ?? {} });
      } catch (e) {
        clearTimeout(timer);
        this.pending.delete(id);
        resolve({ v: 1, id, ok: false, error: this.failure("INTERNAL", String(e)) });
      }
    });
  }

  async call(op: string, data?: unknown): Promise<Extract<Incoming, { id: string }>> {
    if (!this.port) this.ready = this.connect();
    try {
      await this.ready;
    } catch (e) {
      return { v: 1, id: "_", ok: false, error: e as ErrorBody };
    }
    return op === "hello" ? { v: 1, id: "_", ok: true, data: this.hello } : this.send(op, data);
  }
}

export default defineBackground(() => {
  const link = new EngineLink();
  const pages = new Set<PagePort>();
  const broadcast = (m: ToPage) => {
    for (const p of pages) {
      try {
        p.postMessage(m);
      } catch {
        pages.delete(p);
      }
    }
  };
  link.onStatus = (status) => broadcast({ type: "status", status, hello: link.hello, detail: link.detail });
  link.onEvent = (message) => {
    broadcast({ type: "event", message });
    // Remember whether work is pending so the next browser start reconnects once.
    if (message.event === "job.changed") {
      const s = message.data.state;
      if (["queued", "inspecting", "downloading", "merging", "converting", "verifying"].includes(s)) {
        void browser.storage.local.set({ activeWork: true });
      }
    } else if (message.event === "engine.stopping" && message.data.reason === "idle") {
      void browser.storage.local.set({ activeWork: false });
    }
  };

  browser.runtime.onConnect.addListener((port) => {
    if (port.name !== "page" || port.sender?.id !== browser.runtime.id) return;
    pages.add(port);
    port.postMessage({ type: "status", status: link.status, hello: link.hello, detail: link.detail } satisfies ToPage);
    port.onDisconnect.addListener(() => pages.delete(port));
    port.onMessage.addListener(async (raw: unknown) => {
      const msg = raw as ToBackground;
      if (msg.type === "openDashboard") {
        await openPage("dashboard", msg.hash ?? "");
        return;
      }
      if (msg.type !== "call") return;
      const r = await link.call(msg.op, msg.data);
      const reply: ToPage = r.ok ? { type: "result", id: msg.id, ok: true, data: r.data } : { type: "result", id: msg.id, ok: false, error: r.error };
      try {
        port.postMessage(reply);
      } catch {
        // page closed meanwhile; the job state is in the engine anyway
      }
    });
  });

  browser.runtime.onInstalled.addListener(async ({ reason }) => {
    await browser.contextMenus.removeAll();
    browser.contextMenus.create({ id: "et-link", title: t.menu.downloadLink, contexts: ["link"] });
    browser.contextMenus.create({ id: "et-media", title: t.menu.downloadMedia, contexts: ["video", "audio"] });
    if (reason === "install") {
      // Already installed for another browser: skip the setup screen entirely.
      const r = await link.call("hello");
      await openPage(r.ok ? "dashboard" : "setup", r.ok ? "#/home" : "");
    }
  });

  browser.contextMenus.onClicked.addListener(async (info) => {
    const url = info.linkUrl ?? info.srcUrl;
    if (!url || !/^https?:/i.test(url)) return;
    // The click is the user action that allows analysing this URL.
    await openPage("dashboard", `#/home?url=${encodeURIComponent(url)}`);
  });

  // Reconnect once after a browser start only if work was pending (e.g. after a crash).
  browser.runtime.onStartup.addListener(async () => {
    const { activeWork } = await browser.storage.local.get("activeWork");
    if (activeWork) await link.call("hello");
  });
});

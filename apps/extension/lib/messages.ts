// Messages between extension pages (popup, dashboard, setup) and the background.
import type { ErrorBody, HelloResponse, Incoming } from "@easytools/protocol";

export type EngineStatus = "idle" | "connecting" | "ready" | "sleeping" | "missing" | "incompatible" | "error";

export type ToBackground =
  | { type: "call"; id: string; op: string; data?: unknown }
  | { type: "openDashboard"; hash?: string };

export type ToPage =
  | { type: "status"; status: EngineStatus; hello?: HelloResponse; detail?: string }
  | { type: "result"; id: string; ok: true; data: unknown }
  | { type: "result"; id: string; ok: false; error: ErrorBody }
  | { type: "event"; message: Extract<Incoming, { event: string }> };

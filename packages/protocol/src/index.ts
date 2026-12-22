export type { AttachRequest } from "./generated/AttachRequest";
export type { BrowserFamily } from "./generated/BrowserFamily";
export type { ComponentInfo } from "./generated/ComponentInfo";
export type { ErrorAction } from "./generated/ErrorAction";
export type { ErrorBody } from "./generated/ErrorBody";
export type { ErrorCode } from "./generated/ErrorCode";
export type { Event } from "./generated/Event";
export type { EventKind } from "./generated/EventKind";
export type { HelloRequest } from "./generated/HelloRequest";
export type { HelloResponse } from "./generated/HelloResponse";
export type { UpdateState } from "./generated/UpdateState";
export type { UpdateStatus } from "./generated/UpdateStatus";
export type { HistoryClearRequest } from "./generated/HistoryClearRequest";
export type { InspectRequest } from "./generated/InspectRequest";
export type { JobAction } from "./generated/JobAction";
export type { JobCreateRequest } from "./generated/JobCreateRequest";
export type { JobCreateResponse } from "./generated/JobCreateResponse";
export type { JobListRequest } from "./generated/JobListRequest";
export type { JobListResponse } from "./generated/JobListResponse";
export type { JobPriorityRequest } from "./generated/JobPriorityRequest";
export type { JobRef } from "./generated/JobRef";
export type { JobSnapshot } from "./generated/JobSnapshot";
export type { JobState } from "./generated/JobState";
export type { ListScope } from "./generated/ListScope";
export type { RawRequest } from "./generated/RawRequest";
export type { Response } from "./generated/Response";
export type { Settings } from "./generated/Settings";
export type { SettingsPatch } from "./generated/SettingsPatch";
export type { SourceInfo } from "./generated/SourceInfo";
export type { SourceKind } from "./generated/SourceKind";
export type { StoppingInfo } from "./generated/StoppingInfo";

// Constants mirrored from packages/protocol/rust/src/lib.rs (checked by test/compat.test.ts).
export const PROTOCOL_VERSION = 1;
export const MIN_PROTOCOL_VERSION = 1;
export const MAX_PAGE = 100;
export const HOST_NAME_RELEASE = "app.easytools.engine";
export const HOST_NAME_DEV = "app.easytools.engine_dev";

export const OPS = [
  "hello",
  "source.inspect",
  "source.pickFile",
  "output.pickFolder",
  "job.create",
  "job.list",
  "job.get",
  "job.pause",
  "job.resume",
  "job.cancel",
  "job.retry",
  "job.priority",
  "result.reveal",
  "history.clear",
  "settings.get",
  "settings.update",
  "updates.check",
  "updates.apply",
] as const;
export type Op = (typeof OPS)[number];

import type { ErrorBody } from "./generated/ErrorBody";
import type { JobSnapshot } from "./generated/JobSnapshot";

/** Incoming message from the engine: a response to a request or an event. */
export type Incoming =
  | { v: number; id: string; ok: true; data?: unknown }
  | { v: number; id: string; ok: false; error: ErrorBody }
  | { v: number; event: "job.changed"; data: JobSnapshot }
  | { v: number; event: "engine.stopping"; data: { reason: string } };

export function isResponse(m: unknown): m is Extract<Incoming, { id: string }> {
  return typeof m === "object" && m !== null && typeof (m as { id?: unknown }).id === "string" && typeof (m as { ok?: unknown }).ok === "boolean";
}

export function isEvent(m: unknown): m is Extract<Incoming, { event: string }> {
  return typeof m === "object" && m !== null && typeof (m as { event?: unknown }).event === "string";
}

/** Keep the newest snapshot per job (events may arrive after a fresh list). */
export function newer(a: JobSnapshot | undefined, b: JobSnapshot): boolean {
  return !a || b.revision >= a.revision;
}

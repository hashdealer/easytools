import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { MAX_PAGE, MIN_PROTOCOL_VERSION, OPS, PROTOCOL_VERSION, isEvent, isResponse } from "../src/index";
import type { JobSnapshot, Response } from "../src/index";
import messages from "../fixtures/messages.json";
import valid from "../fixtures/requests.valid.json";

const rustLib = readFileSync(resolve(__dirname, "../rust/src/lib.rs"), "utf8");

describe("TS mirror of the Rust protocol", () => {
  it("constants match", () => {
    expect(rustLib).toContain(`pub const PROTOCOL_VERSION: u32 = ${PROTOCOL_VERSION};`);
    expect(rustLib).toContain(`pub const MIN_PROTOCOL_VERSION: u32 = ${MIN_PROTOCOL_VERSION};`);
    expect(rustLib).toContain(`pub const MAX_PAGE: u32 = ${MAX_PAGE};`);
  });

  it("op list matches Rust OPS", () => {
    const block = rustLib.slice(rustLib.indexOf("pub const OPS"), rustLib.indexOf("];", rustLib.indexOf("pub const OPS")));
    const rustOps = [...block.matchAll(/"([a-zA-Z.]+)"/g)].map((m) => m[1]);
    expect([...OPS]).toEqual(rustOps);
  });

  it("every fixture op is known", () => {
    for (const r of valid) expect(OPS).toContain(r.op);
  });

  it("fixtures classify and type-check", () => {
    for (const r of messages.responses) {
      expect(isResponse(r)).toBe(true);
      const typed: Response = r as Response;
      expect(typed.v).toBe(1);
    }
    for (const e of messages.events) expect(isEvent(e)).toBe(true);
    const snap = messages.events[0].data as unknown as JobSnapshot;
    expect(snap.actions).toContain("pause");
  });
});

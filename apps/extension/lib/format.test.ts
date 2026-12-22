import { describe, expect, it } from "vitest";
import { bytes, duration, size } from "./format";

describe("format", () => {
  it("bytes", () => {
    expect(bytes(512)).toBe("512 Б");
    expect(bytes(1536)).toBe("1,5 КиБ");
    expect(bytes(48 * 1024 * 1024)).toBe("48 МиБ");
  });
  it("size marks estimates and unknowns", () => {
    expect(size(undefined)).toBe("Размер неизвестен");
    expect(size(2048, true)).toBe("≈ 2 КиБ");
  });
  it("duration", () => {
    expect(duration(45)).toBe("45 с");
    expect(duration(3723)).toBe("1 ч 2 мин");
  });
});

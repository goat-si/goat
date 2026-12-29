import { describe, expect, it } from "vitest";
import { asRecord, isRecord, nonEmptyString } from "./records.ts";

describe("shared/records", () => {
  it("recognizes plain object records and rejects primitives, null, and arrays", () => {
    expect(isRecord({})).toBe(true);
    expect(isRecord({ a: 1 })).toBe(true);
    expect(isRecord(Object.create(null))).toBe(true);
    expect(isRecord(null)).toBe(false);
    expect(isRecord(undefined)).toBe(false);
    expect(isRecord([])).toBe(false);
    expect(isRecord(["a"])).toBe(false);
    expect(isRecord("text")).toBe(false);
    expect(isRecord(42)).toBe(false);
    expect(isRecord(true)).toBe(false);
  });

  it("narrows via asRecord or returns null", () => {
    const obj = { ok: true };
    expect(asRecord(obj)).toBe(obj);
    expect(asRecord(null)).toBeNull();
    expect(asRecord([1, 2])).toBeNull();
    expect(asRecord("x")).toBeNull();
  });

  it("extracts trimmed non-empty strings or undefined", () => {
    expect(nonEmptyString("hello")).toBe("hello");
    expect(nonEmptyString("  padded  ")).toBe("padded");
    expect(nonEmptyString("")).toBeUndefined();
    expect(nonEmptyString("   \t\n  ")).toBeUndefined();
    expect(nonEmptyString(null)).toBeUndefined();
    expect(nonEmptyString(undefined)).toBeUndefined();
    expect(nonEmptyString(123)).toBeUndefined();
    expect(nonEmptyString({})).toBeUndefined();
  });
});

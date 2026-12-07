import { describe, expect, it } from "vitest";
import type { StoragePort } from "./ports.ts";
import { loadStoredJson, saveStoredJson } from "./storage.ts";

const memory = (seed: Record<string, string> = {}, faults: { get?: boolean; set?: boolean } = {}) => {
  const data = new Map(Object.entries(seed));
  const port: StoragePort = {
    getItem: (key) => { if (faults.get) throw new Error("get"); return data.get(key) ?? null; },
    setItem: (key, value) => { if (faults.set) throw new Error("set"); data.set(key, value); },
    removeItem: (key) => { data.delete(key); },
  };
  return { data, port };
};

describe("stored JSON", () => {
  it("loads any valid JSON as is and falls back when the key is missing", () => {
    expect(loadStoredJson(() => memory({ k: "[1,2]" }).port, "k", () => [])).toEqual([1, 2]);
    expect(loadStoredJson(() => memory({ k: "null" }).port, "k", () => [])).toBeNull();
    expect(loadStoredJson(() => memory({ k: '{"a":1}' }).port, "k", () => [])).toEqual({ a: 1 });
    expect(loadStoredJson(() => memory().port, "k", () => "fallback")).toBe("fallback");
  });

  it("falls back when the store cannot be found, read or parsed", () => {
    expect(loadStoredJson(() => { throw new Error("blocked"); }, "k", () => "fb")).toBe("fb");
    expect(loadStoredJson(() => memory({ k: "[]" }, { get: true }).port, "k", () => "fb")).toBe("fb");
    expect(loadStoredJson(() => memory({ k: "{nope" }).port, "k", () => "fb")).toBe("fb");
    expect(loadStoredJson(() => memory({ k: "" }).port, "k", () => "fb")).toBe("fb");
  });

  it("looks the store up on every call", () => {
    let lookups = 0;
    const { port } = memory({ k: "1" });
    const storage = () => { lookups++; return port; };
    loadStoredJson(storage, "k", () => 0);
    saveStoredJson(storage, "k", 2);
    expect(lookups).toBe(2);
  });

  it("saves JSON, and reports false without writing when the store, serializing or writing throws", () => {
    const ok = memory();
    expect(saveStoredJson(() => ok.port, "k", [{ a: 1 }])).toBe(true);
    expect(ok.data.get("k")).toBe('[{"a":1}]');
    const cyclic: Record<string, unknown> = {};
    cyclic["self"] = cyclic;
    const bad = memory({ k: "old" });
    expect(saveStoredJson(() => bad.port, "k", cyclic)).toBe(false);
    expect(saveStoredJson(() => bad.port, "k", { n: 1n })).toBe(false);
    expect(bad.data.get("k")).toBe("old");
    expect(saveStoredJson(() => memory({}, { set: true }).port, "k", [])).toBe(false);
    expect(saveStoredJson(() => { throw new Error("blocked"); }, "k", [])).toBe(false);
  });
});

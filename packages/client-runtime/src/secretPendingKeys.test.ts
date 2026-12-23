import { describe, expect, it, vi } from "vite-plus/test";

import { createPendingKeyStore } from "./secretPendingKeys.ts";

const key = (name: string, value: string) => ({ name, value, maskedPreview: "sk-••••" + value.slice(-2), meta: null });

describe("createPendingKeyStore", () => {
  it("keeps values out of lists, listeners and JSON", () => {
    const store = createPendingKeyStore<null>();
    const listener = vi.fn();
    store.subscribe(listener);
    const [added] = store.add("t1", [key("API_KEY", "super-secret-value-1")]);
    expect(store.read(added!.id)).toBe("super-secret-value-1");
    expect(JSON.stringify([store.list("t1"), added, store])).not.toContain("super-secret-value-1");
    expect(listener).toHaveBeenCalledWith();
  });

  it("returns the existing key when the same value is pasted again", () => {
    const store = createPendingKeyStore<null>();
    const [first] = store.add("t1", [key("API_KEY", "value-1")]);
    const [second] = store.add("t1", [key("OTHER", "value-1")]);
    expect(second?.id).toBe(first?.id);
    expect(store.list("t1")).toHaveLength(1);
  });

  it("offers to replace an older key with the same name", () => {
    const store = createPendingKeyStore<null>();
    const [older] = store.add("t1", [key("API_KEY", "value-1")]);
    const [newer] = store.add("t1", [key("API_KEY", "value-2")]);
    expect(newer).toMatchObject({ name: "API_KEY_2", duplicateOfId: older!.id });
    expect(store.replaceDuplicate("t1", newer!.id)).toEqual({
      from: "[secret:API_KEY_2]",
      to: "[secret:API_KEY]",
    });
    expect(store.list("t1").map((item) => item.name)).toEqual(["API_KEY"]);
    expect(store.read(older!.id)).toBe("value-2");
    expect(store.read(newer!.id)).toBeUndefined();
  });

  it("renames only to a free, placeholder-safe name", () => {
    const store = createPendingKeyStore<null>();
    const [a, b] = store.add("t1", [key("A", "value-1"), key("B", "value-2")]);
    expect(store.rename("t1", a!.id, "B")).toEqual({ ok: false, reason: "name_taken" });
    for (const bad of ["", "has space", "x]y", "x=y", "a/b"]) {
      expect(store.rename("t1", a!.id, bad)).toEqual({ ok: false, reason: "invalid_name" });
    }
    expect(store.rename("t1", b!.id, " DEPLOY_KEY ")).toEqual({
      ok: true,
      from: "[secret:B]",
      to: "[secret:DEPLOY_KEY]",
    });
  });

  it("forgets the value on take, remove, save and clear", () => {
    const store = createPendingKeyStore<null>();
    const [a, b, c, d] = store.add("t1", ["a", "b", "c", "d"].map((name) => key(name, "value-" + name)));
    expect(store.take("t1", a!.id)).toEqual({ value: "value-a", placeholder: "[secret:a]" });
    expect(store.take("t1", a!.id)).toBeNull();
    store.remove("t1", b!.id);
    expect(store.beginSave("t1", c!.id)).toBe("value-c");
    expect(store.beginSave("t1", c!.id)).toBeNull();
    expect(store.finishSave("t1", c!.id, { savedRef: "vault:c" })).toMatchObject({ status: "saved" });
    store.clearScope("t1");
    for (const item of [a, b, c, d]) expect(store.read(item!.id)).toBeUndefined();
    expect(store.list("t1")).toEqual([]);
  });

  it("keeps the value after a failed save and drops it when removed during the save", () => {
    const store = createPendingKeyStore<null>();
    const [a, b] = store.add("t1", [key("A", "value-1"), key("B", "value-2")]);
    store.beginSave("t1", a!.id);
    store.finishSave("t1", a!.id, { errorMessage: "Name is taken." });
    expect(store.read(a!.id)).toBe("value-1");
    expect(store.beginSave("t1", a!.id)).toBe("value-1");
    store.beginSave("t1", b!.id);
    store.remove("t1", b!.id);
    expect(store.finishSave("t1", b!.id, { errorMessage: "late" })).toBeNull();
    expect(store.read(b!.id)).toBeUndefined();
  });

  it("frees a saved key's name, and forgets a delivered value", () => {
    const store = createPendingKeyStore<null>();
    const [a] = store.add("t1", [key("A", "value-1")]);
    store.beginSave("t1", a!.id);
    store.finishSave("t1", a!.id, { savedRef: "vault:A" });
    const [again] = store.add("t1", [key("A", "value-2")]);
    expect(again).toMatchObject({ name: "A" });
    expect(again?.duplicateOfId).toBeUndefined();
    store.dropSaved("t1");
    expect(store.list("t1").map((item) => item.id)).toEqual([again!.id]);
    store.forgetValue("t1", "value-2");
    expect(store.list("t1")).toEqual([]);
    expect(store.read(again!.id)).toBeUndefined();
  });

  it("links a key that was renamed to stay unique to the older one", () => {
    const store = createPendingKeyStore<null>();
    const [older] = store.add("t1", [key("API_KEY", "value-1")]);
    const [newer] = store.add("t1", [{ ...key("API_KEY_2", "value-2"), wantedName: "API_KEY" }]);
    expect(newer).toMatchObject({ name: "API_KEY_2", duplicateOfId: older!.id });
  });

  it("moves a new thread's keys to the created thread and keeps threads apart", () => {
    const store = createPendingKeyStore<null>();
    const [a] = store.add("draft:new", [key("A", "value-1")]);
    store.moveScope("draft:new", "draft:t9");
    expect(store.list("draft:new")).toEqual([]);
    expect(store.list("draft:t9")[0]).toMatchObject({ id: a!.id, scopeKey: "draft:t9" });
    expect(store.take("draft:new", a!.id)).toBeNull();
  });

  it("refuses a key as a name, because the agent reads names", () => {
    const store = createPendingKeyStore<null>();
    const pasted = "ghp_" + "a1B2c3D4e5".repeat(4);
    const [key] = store.add("s", [{ name: "TOKEN", value: "v", maskedPreview: "x", meta: null }]);
    expect(store.rename("s", key!.id, pasted)).toEqual({ ok: false, reason: "invalid_name" });
    const [added] = store.add("s", [{ name: pasted, value: "w", maskedPreview: "x", meta: null }]);
    expect(added!.placeholder).toBe("[secret:SECRET]");
  });

  it("stores thousands of keys that all want one name", () => {
    const store = createPendingKeyStore<null>();
    const many = Array.from({ length: 6000 }, (_, index) => key("API_TOKEN", "value-" + index));
    const added = store.add("t1", many);
    expect(new Set(added.map((item) => item.name)).size).toBe(6000);
    expect(added[5999]!.name).toBe("API_TOKEN_6000");
  });

  it("finishes a save after its key moved to the created thread", () => {
    const store = createPendingKeyStore<null>();
    const [a] = store.add("draft:new", [key("A", "value-1")]);
    store.beginSave("draft:new", a!.id);
    store.moveScope("draft:new", "draft:t9");
    store.finishSave("draft:new", a!.id, { savedRef: "vault:A" });
    expect(store.list("draft:t9")[0]).toMatchObject({ status: "saved", savedRef: "vault:A" });
    expect(store.list("draft:new")).toEqual([]);
  });
});

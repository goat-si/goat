import { describe, expect, it } from "vite-plus/test";
import { createMemoryKvBackend } from "./hot-shell-store";
import { createDisplayStore, DISPLAY_TTL } from "./pairedDisplayCache";

describe("paired display data", () => {
  it("restores only for the same owner and pairing and expires without touching other machines", async () => {
    const kv = createMemoryKvBackend();
    let now = 10;
    let scope = "owner-a";
    const deps = {
      kv,
      now: () => now,
      scopes: async () => [scope],
      seal: async (value: string) => [...value].reverse().join(""),
      open: async (value: string) => [...value].reverse().join(""),
    };
    const first = createDisplayStore(deps);
    await first.write("a", "fleet", "member");
    await first.write("b", "fleet", "other");
    const next = createDisplayStore(deps);
    expect(await next.read("a", "fleet")).toBe("member");
    scope = "owner-b";
    expect(await next.read("a", "fleet")).toBeNull();
    scope = "owner-a";
    next.clear("a");
    expect(await next.read("a", "fleet")).toBeNull();
    expect(await next.read("b", "fleet")).toBe("other");
    now += DISPLAY_TTL;
    expect(await next.read("b", "fleet")).toBeNull();
  });

  it("does not let a write or read outlive removal, even on a same-id re-pair", async () => {
    const kv = createMemoryKvBackend();
    const gate = Promise.withResolvers<string[]>();
    const store = createDisplayStore({
      kv,
      now: Date.now,
      scopes: () => gate.promise,
      seal: async (s: string) => s,
      open: async (s: string) => s,
    });
    const pending = store.write("a", "fleet", "member");
    store.clear("a");
    gate.resolve(["pair"]);
    await pending;
    expect(await store.read("a", "fleet")).toBeNull();
  });
});

it("binds sealed rosters to owner, machine, timestamp and the durable fence across restarts", async () => {
  const kv = createMemoryKvBackend();
  const next = () => createDisplayStore({
    kv, now: () => 10, scopes: async () => [],
    seal: async value => value, open: async value => value,
  });
  const store = next();
  const raw = await store.rosterLease("a", "owner").seal("member", 10);
  expect(await next().rosterLease("a", "owner").open(raw!, 10)).toBe("member");
  expect(await store.rosterLease("b", "owner").open(raw!, 10)).toBeNull();
  expect(await store.rosterLease("a", "other").open(raw!, 10)).toBeNull();
  expect(await store.rosterLease("a", "owner").open(raw!, 9)).toBeNull();
  store.clear("a");
  expect(await next().rosterLease("a", "owner").open(raw!, 10)).toBeNull();
});

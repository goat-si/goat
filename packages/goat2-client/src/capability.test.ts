import { describe, expect, it } from "vitest";
import { createClientWatch, createOwnedFlags } from "./capability.ts";

const counted = <S extends { subscribe: (listener: () => void) => () => void }>(store: S) => {
  const seen = { count: 0 };
  store.subscribe(() => { seen.count++; });
  return seen;
};

describe("createOwnedFlags", () => {
  it("git pull: a claim always notifies; update and release only for the owner, even with the value unchanged", () => {
    const flags = createOwnedFlags<boolean>({ notifyClaim: "always" });
    const seen = counted(flags);
    const old = {}, current = {};
    expect(flags.read("host")).toBeUndefined();
    flags.claim("host", old, false);
    flags.claim("host", old, false);
    expect(seen.count).toBe(2);
    flags.update("host", old, false);
    expect(seen.count).toBe(3);
    flags.claim("host", current, false);
    flags.update("host", old, true);
    flags.release("host", old);
    expect([flags.read("host"), seen.count]).toEqual([false, 4]);
    flags.update("host", current, true);
    flags.release("host", current);
    flags.release("host", current);
    expect([flags.read("host"), seen.count]).toEqual([undefined, 6]);
  });

  it("remote panel: a claim from any owner notifies only on a changed value; release notifies for the owner", () => {
    const flags = createOwnedFlags<boolean>({ notifyClaim: "changed" });
    const seen = counted(flags);
    const a = {}, b = {};
    flags.claim("env", a, false);
    expect(seen.count).toBe(1);
    flags.claim("env", b, false);
    expect(seen.count).toBe(1);
    flags.release("env", a);
    expect([flags.read("env"), seen.count]).toEqual([false, 1]);
    flags.claim("env", b, true);
    flags.release("env", b);
    expect([flags.read("env"), seen.count]).toEqual([undefined, 3]);
  });

  it("git text generation: a released environment keeps its value under an owner nobody holds", () => {
    const flags = createOwnedFlags<boolean>({ notifyClaim: "always", release: { keep: false } });
    const seen = counted(flags);
    const owner = {};
    flags.claim("env", owner, false);
    flags.update("env", owner, true);
    flags.release("env", owner);
    expect([flags.read("env"), seen.count]).toEqual([false, 3]);
    flags.update("env", owner, true);
    flags.release("env", owner);
    expect([flags.read("env"), seen.count]).toEqual([false, 3]);
    const next = {};
    flags.claim("env", next, false);
    flags.update("env", next, true);
    expect([flags.read("env"), seen.count]).toEqual([true, 5]);
  });

  it("calls listeners once each, in subscription order, and keeps stores and environments apart", () => {
    const flags = createOwnedFlags<boolean>({ notifyClaim: "always" });
    const other = createOwnedFlags<boolean>({ notifyClaim: "always" });
    const calls: string[] = [];
    const first = () => calls.push("first");
    flags.subscribe(first);
    const stopFirstAgain = flags.subscribe(first);
    const stopSecond = flags.subscribe(() => calls.push("second"));
    const owner = {};
    flags.claim("a", owner, true);
    expect(calls).toEqual(["first", "second"]);
    expect([flags.read("b"), other.read("a")]).toEqual([undefined, undefined]);
    stopSecond();
    stopFirstAgain();
    flags.update("a", owner, false);
    expect(calls).toEqual(["first", "second"]);
  });
});

describe("createClientWatch", () => {
  const fakeWatch = () => {
    const state = { starts: 0, stops: 0, emit: (_value: boolean | null) => {} };
    const start = (emit: (value: boolean | null) => void) => {
      state.starts++;
      state.emit = emit;
      return () => { state.stops++; };
    };
    return { state, start };
  };

  it("starts one watch per client and key, drops same-value emissions and forgets the value after the last listener", () => {
    const watch = createClientWatch<string, boolean | null>();
    const client = {};
    const { state, start } = fakeWatch();
    let changes = 0;
    const stopA = watch.subscribe(client, "flag", start, () => { changes++; });
    const stopB = watch.subscribe(client, "flag", start, () => { changes++; });
    expect(state.starts).toBe(1);
    expect(watch.read(client, "flag")).toBeNull();
    state.emit(null);
    expect(changes).toBe(0);
    state.emit(true);
    state.emit(true);
    expect([watch.read(client, "flag"), changes]).toEqual([true, 2]);
    stopA();
    expect([state.stops, watch.read(client, "flag")]).toEqual([0, true]);
    stopB();
    stopB();
    expect([state.stops, watch.read(client, "flag")]).toEqual([1, null]);
    watch.subscribe(client, "flag", start, () => {});
    expect(state.starts).toBe(2);
  });

  it("takes a synchronous first emission and stops before it forgets the value", () => {
    const watch = createClientWatch<string, boolean | null>();
    const client = {};
    let readInStop: boolean | null | undefined;
    let changes = 0;
    const stop = watch.subscribe(client, "flag", (emit) => {
      emit(false);
      return () => { readInStop = watch.read(client, "flag"); };
    }, () => { changes++; });
    expect([watch.read(client, "flag"), changes]).toEqual([false, 1]);
    stop();
    expect([readInStop, watch.read(client, "flag")]).toEqual([false, null]);
  });

  it("keeps clients and keys apart", () => {
    const watch = createClientWatch<string, boolean | null>();
    const one = {}, two = {};
    const a = fakeWatch(), b = fakeWatch(), c = fakeWatch();
    watch.subscribe(one, "x", a.start, () => {});
    watch.subscribe(one, "y", b.start, () => {});
    watch.subscribe(two, "x", c.start, () => {});
    a.state.emit(true);
    b.state.emit(false);
    expect([watch.read(one, "x"), watch.read(one, "y"), watch.read(two, "x"), watch.read(two, "z")]).toEqual([true, false, null, null]);
  });
});

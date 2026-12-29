import { describe, expect, it } from "vitest";
import { createClientWatch } from "./capability.ts";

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

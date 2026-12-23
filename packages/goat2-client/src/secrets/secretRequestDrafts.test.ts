import { describe, expect, it } from "vitest";

import {
  createSecretRequestDraftStore,
  EMPTY_SECRET_REQUEST_DRAFT,
  SECRET_REQUEST_DRAFT_TTL_MS,
} from "./secretRequestDrafts.ts";

const draft = { secret: "typed-value", username: "jun", setupKey: "" };

function harness(options?: { readonly timersFire?: boolean }) {
  let time = 0;
  const timers = new Set<{ at: number; run: () => void }>();
  const store = createSecretRequestDraftStore({
    now: () => time,
    schedule: (run, delay) => {
      const timer = { at: time + delay, run };
      timers.add(timer);
      return () => {
        timers.delete(timer);
      };
    },
  });
  const advance = (ms: number) => {
    time += ms;
    if (options?.timersFire === false) return;
    for (const timer of [...timers]) {
      if (timer.at <= time) {
        timers.delete(timer);
        timer.run();
      }
    }
  };
  return { store, advance, timers };
}

describe("createSecretRequestDraftStore", () => {
  it("survives a thread switch for just under two minutes", () => {
    const { store, advance } = harness();
    store.write("t1:r1", draft);
    store.release("t1:r1");
    advance(SECRET_REQUEST_DRAFT_TTL_MS - 1000);
    expect(store.read("t1:r1")).toEqual(draft);
    advance(2000);
    expect(store.read("t1:r1")).toBe(EMPTY_SECRET_REQUEST_DRAFT);
  });

  it("does not expire while the card is on screen, and restarts the limit on each switch", () => {
    const { store, advance, timers } = harness();
    store.hold("t1:r1");
    store.write("t1:r1", draft);
    advance(SECRET_REQUEST_DRAFT_TTL_MS * 3);
    expect(store.read("t1:r1")).toEqual(draft);
    store.release("t1:r1");
    advance(SECRET_REQUEST_DRAFT_TTL_MS - 1);
    store.hold("t1:r1");
    expect(timers.size).toBe(0);
    advance(SECRET_REQUEST_DRAFT_TTL_MS);
    expect(store.read("t1:r1")).toEqual(draft);
  });

  it("expires when no card is on screen to hold it", () => {
    const { store, advance } = harness();
    store.write("t1:r1", draft);
    advance(SECRET_REQUEST_DRAFT_TTL_MS + 1);
    expect(store.read("t1:r1")).toBe(EMPTY_SECRET_REQUEST_DRAFT);
  });

  it("expires by the clock even when the timer never ran", () => {
    const { store, advance } = harness({ timersFire: false });
    store.write("t1:r1", draft);
    store.release("t1:r1");
    advance(SECRET_REQUEST_DRAFT_TTL_MS);
    expect(store.read("t1:r1")).toBe(EMPTY_SECRET_REQUEST_DRAFT);
  });

  it("clears at once on an answer or an emptied field, and keeps requests apart", () => {
    const { store } = harness();
    store.write("t1:r1", draft);
    store.write("t1:r2", draft);
    store.clear("t1:r1");
    expect(store.read("t1:r1")).toBe(EMPTY_SECRET_REQUEST_DRAFT);
    expect(store.read("t1:r2")).toEqual(draft);
    store.write("t1:r2", EMPTY_SECRET_REQUEST_DRAFT);
    expect(store.read("t1:r2")).toBe(EMPTY_SECRET_REQUEST_DRAFT);
    expect(JSON.stringify(store)).not.toContain("typed-value");
  });

  it("starts the limit when the last of two cards for one request leaves", () => {
    const { store, timers } = harness();
    store.hold("t1:r1");
    store.hold("t1:r1");
    store.write("t1:r1", draft);
    store.release("t1:r1");
    expect(timers.size).toBe(0);
    store.release("t1:r1");
    expect(timers.size).toBe(1);
  });
});

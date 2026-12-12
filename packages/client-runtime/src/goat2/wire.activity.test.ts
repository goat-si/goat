import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { Effect, Exit, Scope } from "effect";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { HOST_SILENCE_TIMEOUT_MS, makeGoat2Wire } from "./wire.ts";

// PRD Part 12 P12-9: frames the phone's Rust client core keeps never arrive as "message"; the phone socket reports them
// as its own "activity" event instead, and the wire counts that as inbound traffic for its silence watchdog.

/** A wire on a host double, built synchronously so fake timers drive its watchdog. */
function open(host = makeHostDouble()) {
  const scope = Effect.runSync(Scope.make());
  const wire = Effect.runSync(Scope.provide(scope)(makeGoat2Wire(host.socket)));
  return { host, wire, close: () => Effect.runSync(Scope.close(scope, Exit.void)) };
}

describe("wire transport activity", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("stays open for 120 s on activity alone, with no message", () => {
    expect(HOST_SILENCE_TIMEOUT_MS).toBe(90_000);
    const a = open();
    for (let second = 1; second <= 120; second++) {
      vi.advanceTimersByTime(1_000);
      a.host.activity();
    }
    expect(a.host.socket.readyState).toBe(1);
    expect(a.wire.responsive).toBe(true);
    expect(a.wire.inboundFrames).toBe(0);

    // The stream stops: the watchdog closes the wire 90 s after the last heartbeat, as after the last message.
    vi.advanceTimersByTime(HOST_SILENCE_TIMEOUT_MS - 1_000);
    expect(a.host.socket.readyState).toBe(1);
    vi.advanceTimersByTime(1_000);
    expect(a.host.socket.readyState).toBe(3);
    expect(a.wire.responsive).toBe(false);
    a.close();
  });

  it("a dead host still trips its 90 s watchdog while another host streams", () => {
    const streaming = open();
    const dead = open();
    for (let second = 1; second <= 89; second++) {
      vi.advanceTimersByTime(1_000);
      streaming.host.activity();
    }
    expect(dead.host.socket.readyState).toBe(1);
    vi.advanceTimersByTime(1_000);
    streaming.host.activity();
    expect(dead.host.socket.readyState).toBe(3);
    for (let second = 1; second <= 30; second++) {
      vi.advanceTimersByTime(1_000);
      streaming.host.activity();
    }
    expect(streaming.host.socket.readyState).toBe(1);
    expect(streaming.wire.responsive).toBe(true);
    streaming.close();
    dead.close();
  });

  it("stops listening for activity once closed", () => {
    const silent = open();
    expect(silent.host.listenerCount("activity")).toBe(1);
    vi.advanceTimersByTime(HOST_SILENCE_TIMEOUT_MS);
    expect(silent.host.socket.readyState).toBe(3);
    expect(silent.host.listenerCount("activity")).toBe(0);
    silent.close();

    const disposed = open();
    disposed.close();
    expect(disposed.host.listenerCount("activity")).toBe(0);
  });
});


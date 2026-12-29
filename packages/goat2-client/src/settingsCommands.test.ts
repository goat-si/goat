import { describe, expect, it } from "vitest";
import type { ClientFrame, CommandError } from "@goat2/contracts-rs";
import {
  awaitHostAnswer,
  type PendingAnswerPort,
} from "./settingsCommands.ts";

function fakeTimers() {
  const handles = new Map<number, () => void>();
  let next = 0;
  return {
    handles,
    port: {
      setTimeout: (cb: () => void) => { handles.set(++next, cb); return next; },
      clearTimeout: (h: unknown) => { handles.delete(h as number); },
    },
    fireAll: () => { for (const [h, cb] of [...handles]) { handles.delete(h); cb(); } },
  };
}

function fakePort(open = true) {
  const timers = fakeTimers();
  let id = 0;
  const port: PendingAnswerPort & { sent: ClientFrame[] } = {
    sent: [],
    isOpen: () => open,
    newId: () => "req-" + ++id,
    send: (frame) => { port.sent.push(frame); },
    pending: new Map(),
    timers: timers.port,
  };
  return { port, timers };
}

describe("awaitHostAnswer", () => {
  it("times out with the given error and forgets the request", async () => {
    const { port, timers } = fakePort();
    const tracked = new Set<string>();
    const timeoutError: CommandError = { code: "timeout", reason: "client_timeout", message: "slow", retryable: true };
    const answer = awaitHostAnswer(port, { frame: (reqId) => ({ type: "live_view_input", reqId } as unknown as ClientFrame), timeoutMs: 10, track: tracked, timeoutError });
    timers.fireAll();
    await expect(answer).resolves.toEqual({ type: "command_result", reqId: "req-1", ok: false, error: timeoutError });
    expect(port.pending.size).toBe(0);
    expect(tracked.size).toBe(0);
  });

  it("ignores its timer after someone else settled the request", async () => {
    const { port, timers } = fakePort();
    let settled = 0;
    void awaitHostAnswer(port, { frame: (reqId) => ({ type: "x", reqId } as unknown as ClientFrame), timeoutMs: 10 }).then(() => { settled++; });
    port.pending.delete("req-1");
    timers.fireAll();
    await Promise.resolve();
    expect(settled).toBe(0);
  });
});

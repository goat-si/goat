import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createQuitTrace, shouldEmitDesktopHostStopped } from "./quitTrace.ts";
import type { HostState } from "../hostSupervisorContract.ts";

const baseState = (overrides: Partial<HostState> = {}): HostState => ({
  phase: "ready",
  pid: 1234,
  restarts: 0,
  lastExit: null,
  announce: { wsUrl: "ws://127.0.0.1:47321/ws", mcpUrl: null, port: 47321, generation: 1 },
  stuckGroup: null,
  mode: "owned",
  token: "tok",
  owner: null,
  updateNeeded: false,
  replaceQueued: false,
  blockedBy: null,
  lastError: null,
  ...overrides,
});

describe("quitTrace & desktop-host-stopped suppression (Workstream 3d)", () => {
  it("suppresses false desktop-host-stopped during intentional restart (including exited) and clean shutdown", () => {
    const ready = baseState({ phase: "ready" });
    const intentionalRestarting = baseState({ phase: "restarting", pid: null, intentionalRestart: true });
    const exitedDuringIntentionalRestart = baseState({ phase: "exited", pid: null, intentionalRestart: true });
    const startingAfterRestart = baseState({ phase: "starting", pid: 2345, intentionalRestart: true });
    const stopping = baseState({ phase: "stopping", pid: null, intentionalStop: true });
    const stoppedClean = baseState({ phase: "stopped", pid: null, intentionalStop: true });

    assert.equal(shouldEmitDesktopHostStopped(ready, intentionalRestarting), false);
    assert.equal(shouldEmitDesktopHostStopped(intentionalRestarting, exitedDuringIntentionalRestart), false);
    assert.equal(shouldEmitDesktopHostStopped(intentionalRestarting, startingAfterRestart), false);
    assert.equal(shouldEmitDesktopHostStopped(ready, stopping), false);
    assert.equal(shouldEmitDesktopHostStopped(stopping, stoppedClean), false);
    // Unexpected transition from ready -> stopped without intentionalStop must still emit
    assert.equal(shouldEmitDesktopHostStopped(ready, baseState({ phase: "stopped", pid: null })), true);
  });

  it("emits desktop-host-stopped on unexpected crashes, timeouts, and stuck groups", () => {
    const ready = baseState({ phase: "ready" });
    for (const phase of ["crash-loop", "exited", "start-timeout", "stuck"] as const) {
      assert.equal(shouldEmitDesktopHostStopped(ready, baseState({ phase, pid: null })), true, phase);
    }
  });

  it("records bounded timestamped quit-trace phases with monotonic elapsedMs", () => {
    let clock = 10_000;
    const lines: string[] = [];
    const trace = createQuitTrace({
      trigger: "update",
      traceId: "abcd1234",
      now: () => clock,
      log: (line) => lines.push(line),
    });
    trace.mark("before-quit", "hostStopped=false");
    clock += 45;
    trace.mark("host-stop", "done");
    clock += 120;
    trace.mark("app-exit", "code=0");

    const snap = trace.snapshot();
    assert.equal(snap.length, 3);
    assert.equal(snap[0]?.elapsedMs, 0);
    assert.equal(snap[1]?.elapsedMs, 45);
    assert.equal(snap[2]?.elapsedMs, 165);
    assert.match(lines[0] ?? "", /quit-trace\[abcd1234\] trigger=update phase=before-quit elapsedMs=0/u);
  });
});

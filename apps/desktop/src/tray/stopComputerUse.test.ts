import assert from "node:assert/strict";
import { it } from "node:test";
import {
  resolveHostEmergencyStopTarget,
  stopComputerUseOnHost,
  TRAY_STOP_COMPUTER_USE_REASON,
  type StopComputerUseSocket,
} from "./stopComputerUse.ts";

class FakeStopSocket implements StopComputerUseSocket {
  readonly sent: string[] = [];
  closed = false;
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { readonly data: unknown }) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;

  send(text: string): void {
    this.sent.push(text);
  }

  close(): void {
    this.closed = true;
  }
}

it("resolves host emergency-stop target from live supervisor state or host.json fallback", () => {
  assert.deepEqual(
    resolveHostEmergencyStopTarget(
      { phase: "ready", token: "tok-live", announce: { wsUrl: "ws://127.0.0.1:3873/ws" } },
      () => ({ port: 9999, token: "tok-disk" }),
    ),
    { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-live" },
  );

  assert.deepEqual(
    resolveHostEmergencyStopTarget(
      { phase: "starting", token: null, announce: null },
      () => ({ port: 3873, token: "tok-disk" }),
    ),
    { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-disk" },
  );

  assert.equal(
    resolveHostEmergencyStopTarget({ phase: "exited", token: null, announce: null }, () => null),
    null,
  );
});

it("sends stop_computer_use directly to goat2-host over WebSocket with zero open renderer windows", async () => {
  const urls: string[] = [];
  const socket = new FakeStopSocket();
  let idSeq = 0;
  const pending = stopComputerUseOnHost({
    target: { wsUrl: "ws://127.0.0.1:3873/ws", token: "secret-ui-token" },
    makeId: () => `id-${++idSeq}`,
    connect: (url) => {
      urls.push(url);
      return socket;
    },
  });

  assert.equal(urls.length, 1);
  assert.equal(urls[0], "ws://127.0.0.1:3873/ws?token=secret-ui-token");

  socket.onopen?.({});
  assert.equal(socket.sent.length, 1);
  assert.deepEqual(JSON.parse(socket.sent[0]!), {
    type: "stop_computer_use",
    reqId: "id-1",
    clientRequestId: "id-2",
    reason: TRAY_STOP_COMPUTER_USE_REASON,
  });

  // Unrelated frames are ignored until matching command_result arrives.
  socket.onmessage?.({ data: JSON.stringify({ type: "computer_use_state", emergencyStopped: true }) });
  socket.onmessage?.({
    data: JSON.stringify({ type: "command_result", reqId: "id-1", ok: true }),
  });

  const outcome = await pending;
  assert.deepEqual(outcome, { ok: true });
  assert.equal(socket.closed, true);
});

it("fails closed without throwing when host is unavailable, refuses, disconnects, or times out", async () => {
  const logs: string[] = [];
  const noTarget = await stopComputerUseOnHost({
    target: null,
    log: (m) => logs.push(m),
  });
  assert.deepEqual(noTarget, { ok: false, reason: "host_unavailable" });

  // Refused command_result
  const secretToken = "secret-ui-token-xyz";
  const refusedSocket = new FakeStopSocket();
  let seq = 0;
  const refusedPromise = stopComputerUseOnHost({
    target: { wsUrl: "ws://127.0.0.1:3873/ws", token: secretToken },
    makeId: () => `r-${++seq}`,
    connect: () => refusedSocket,
    log: (m) => logs.push(m),
  });
  refusedSocket.onopen?.({});
  refusedSocket.onmessage?.({
    data: JSON.stringify({
      type: "command_result",
      reqId: "r-1",
      ok: false,
      error: { reason: "not_allowed" },
    }),
  });
  assert.deepEqual(await refusedPromise, { ok: false, reason: "not_allowed" });

  // Timeout closes socket cleanly
  const hungSocket = new FakeStopSocket();
  const timedOut = await stopComputerUseOnHost({
    target: { wsUrl: "ws://127.0.0.1:3873/ws", token: secretToken },
    timeoutMs: 50,
    connect: () => hungSocket,
    log: (m) => logs.push(m),
  });
  assert.deepEqual(timedOut, { ok: false, reason: "timeout" });
  assert.equal(hungSocket.closed, true);
  assert.equal(logs.some((line) => line.includes(secretToken)), false);
});

// P0-01.2 (GOAT 1 #1303): a host Stop that reaches the desktop as screen_tab_cancel while an action awaits keeps the
// rest of that action from landing. ScreenRelay.ts with a fake socket and a fake automation port whose CDP lease
// records every effect.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { AgentTabRef, AutomationPort, CdpLease } from "../preview/automation/AutomationPort.ts";
import { createScreenRelay, type RelaySocket } from "./ScreenRelay.ts";

/** The agent browser policy every request carries (Track 6A-2): access on, nothing blocked. */
const OPEN_POLICY = { generation: 0, agentAccess: true, blockedBrowserHosts: [] };

const EPOCH = "0123456789abcdef0123456789abcdef";
const CREDENTIAL = "C".repeat(43);
const id = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;
const REF: AgentTabRef = { threadId: "env:t", tabId: "tab-1", generation: 1 };

class FakeSocket implements RelaySocket {
  sent: Array<Record<string, unknown>> = [];
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { readonly data: unknown }) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  readonly url: string;
  constructor(url: string) {
    this.url = url;
  }
  send(text: string): void {
    this.sent.push(JSON.parse(text) as Record<string, unknown>);
  }
  close(): void {}
  receive(frame: Record<string, unknown>): void {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
}

/** A port whose cdp() runs beforeLease while the action waits for its lease (the window a Stop can land in). */
function leasePort(beforeLease: () => void) {
  const effects: string[] = [];
  const lease: CdpLease = {
    leaseId: "l1",
    ref: REF,
    async send(method, _params, requestId) {
      effects.push(method);
      return { result: {}, receipt: { kind: "dispatched", requestId: requestId ?? "", ref: REF, at: 1 } };
    },
    hold: async () => undefined, end() {},
  };
  const port = {
    version: 1,
    threadId: "env:t",
    epoch: EPOCH,
    async cdp() {
      beforeLease();
      await Promise.resolve();
      return lease;
    },
    subscribe: () => () => undefined,
    dispose() {},
  } as unknown as AutomationPort;
  return { port, effects };
}

function attached(port: AutomationPort) {
  const sockets: FakeSocket[] = [];
  const clock = 1_000;
  const relay = createScreenRelay({
    permissionGuideAvailable: false,
    automation: { epoch: EPOCH, portFor: () => port },
    connect: (url) => {
      const socket = new FakeSocket(url);
      sockets.push(socket);
      return socket;
    },
    machine: "mac",
    log: () => undefined,
    now: () => clock,
    monotonic: () => clock,
    setTimer: (run, ms) => ({ run, ms }),
    clearTimer: () => undefined,
    retryMs: { min: 100, max: 1_000 },
  });
  relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "ui-token", credential: CREDENTIAL });
  const socket = sockets.at(-1)!;
  socket.onopen?.({});
  socket.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true });
  socket.receive({ type: "command_result", reqId: socket.sent.at(-1)!["reqId"], ok: true });
  return socket;
}

const settle = () => new Promise((resolve) => setImmediate(resolve));
const typeText = (n: number) => ({
  type: "screen_tab_request",
  browserPolicy: OPEN_POLICY,
  id: id(n),
  threadKey: "env:t",
  budgetMs: 5_000,
  deadlineAtMs: 6_000,
  request: { op: "type_text", tabRef: REF, text: "secret reply" },
});
const replyTo = (socket: FakeSocket, n: number) => socket.sent.find((f) => f["type"] === "screen_tab_reply" && f["id"] === id(n));

test("a cancel that lands while type_text waits for its lease keeps the text from being inserted", async () => {
  let socket!: FakeSocket;
  const { port, effects } = leasePort(() => socket.receive({ type: "screen_tab_cancel", id: id(1) }));
  socket = attached(port);
  socket.receive(typeText(1));
  await settle();
  assert.deepEqual(effects, [], "nothing reaches the page after the cancel");
  assert.equal(replyTo(socket, 1)?.["outcome"] && (replyTo(socket, 1)!["outcome"] as { kind: string }).kind, "refused");
});

test("without a cancel the same request types, and stray cancels change nothing", async () => {
  let socket!: FakeSocket;
  const { port, effects } = leasePort(() => socket.receive({ type: "screen_tab_cancel", id: id(99) }));
  socket = attached(port);
  socket.receive(typeText(1));
  await settle();
  assert.deepEqual(effects, ["Input.insertText"]);
  assert.equal((replyTo(socket, 1)!["outcome"] as { kind: string }).kind, "ok");
  // A cancel after the reply is ignored, and the id can not be poisoned for a later request either.
  socket.receive({ type: "screen_tab_cancel", id: id(1) });
  socket.receive(typeText(2));
  await settle();
  assert.deepEqual(effects, ["Input.insertText", "Input.insertText"]);
});

test("a repeat of an id still being served is refused, and the cancel still stops the first", async () => {
  let socket!: FakeSocket;
  const { port, effects } = leasePort(() => {
    socket.receive(typeText(1));
    socket.receive({ type: "screen_tab_cancel", id: id(1) });
  });
  socket = attached(port);
  socket.receive(typeText(1));
  await settle();
  assert.deepEqual(effects, [], "neither copy reached the page");
  const replies = socket.sent.filter((f) => f["type"] === "screen_tab_reply" && f["id"] === id(1)).map((f) => (f["outcome"] as { kind: string; reason?: string }));
  assert.deepEqual(replies, [{ kind: "refused", reason: "expired" }, { kind: "refused", reason: "expired" }]);
});

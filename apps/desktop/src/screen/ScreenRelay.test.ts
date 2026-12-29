// Tests for the desktop half of the tab relay (ScreenRelay.ts) with a fake socket, a fake automation port and a manual clock.
import { strict as assert } from "node:assert";
import { createServer } from "node:http";
import { test } from "node:test";
import type { AgentTabRef, AutomationEvent, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";
import { connectRelayWebSocket, createScreenRelay, eventFrame, serveRequest, type RelaySocket, type ScreenRelayDeps } from "./ScreenRelay.ts";
import { packagedGuideAvailable } from "../permissions/guideController.ts";
import { agentBrowserPolicy, installAgentBrowserPolicy, resetAgentBrowserPolicyFloor } from "../preview/automation/browserPolicy.ts";
import { checkAgentEgressUrl } from "../preview/automation/egressGuard.ts";

/** The agent browser policy every request carries (Track 6A-2): access on, nothing blocked. */
const OPEN_POLICY = { generation: 0, agentAccess: true, blockedBrowserHosts: [], captureRedaction: "all" as const };

const EPOCH = "0123456789abcdef0123456789abcdef";
const CREDENTIAL = "C".repeat(43);
const ID = `${EPOCH}.host0123456789abcdef-1:1`;
const REF: AgentTabRef = { threadId: "env:t", tabId: "tab-1", generation: 1 };

class FakeSocket implements RelaySocket {
  sent: Array<Record<string, unknown>> = [];
  closed = false;
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { readonly data: unknown }) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  readonly url: string;
  readonly headers: Record<string, string> | undefined;
  constructor(url: string, headers?: Record<string, string>) {
    this.url = url;
    this.headers = headers;
  }
  send(text: string): void {
    this.sent.push(JSON.parse(text) as Record<string, unknown>);
  }
  close(): void {
    this.closed = true;
  }
  receive(frame: Record<string, unknown>): void {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
}

function fakePort(over: Partial<AutomationPort> = {}) {
  const calls: Array<[string, unknown[]]> = [];
  const listeners = new Set<(event: AutomationEvent) => void>();
  let disposed = false;
  const dispatched = (requestId: string): AutomationReceipt => ({ kind: "dispatched", requestId, ref: REF, at: 1 });
  const port = {
    version: 1,
    threadId: "env:t",
    epoch: EPOCH,
    async openAgentTab(input: { requestId: string; url: string }) {
      calls.push(["open", [input]]);
      return REF;
    },
    async closeAgentTab(requestId: string, ref: AgentTabRef, options?: unknown) {
      calls.push(["close", [requestId, ref, options]]);
      return dispatched(requestId);
    },
    async navigate(requestId: string, ref: AgentTabRef, url: string, options?: unknown) {
      calls.push(["navigate", [requestId, ref, url, options]]);
      return dispatched(requestId);
    },
    async history(requestId: string, ref: AgentTabRef, direction: string, options?: unknown) {
      calls.push(["history", [requestId, ref, direction, options]]);
      return dispatched(requestId);
    },
    async observe(ref: AgentTabRef, options?: unknown) {
      calls.push(["observe", [ref, options]]);
      return { version: 1, ref, url: "http://x.test/", title: "X", elements: [], delivery: { private: true } };
    },
    async logs(ref: AgentTabRef, since: number) {
      calls.push(["logs", [ref, since]]);
      return { version: 1, ref, entries: [], next: since, truncated: false, dropped: 0, omitted: 0, delivery: {} };
    },
    receipt(requestId: string) {
      calls.push(["receipt", [requestId]]);
      return { kind: "unknown", requestId, reason: "not_in_ledger" } as AutomationReceipt;
    },
    subscribe(listener: (event: AutomationEvent) => void) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    dispose() {
      disposed = true;
    },
    ...over,
  } as unknown as AutomationPort;
  return { port, calls, emit: (event: AutomationEvent) => [...listeners].forEach((l) => l(event)), disposed: () => disposed, listeners };
}

function harness(port = fakePort(), guide?: ScreenRelayDeps["guide"], permissionGuideAvailable = !!guide) {
  let clock = 1_000;
  /** How far this desktop's wall clock is from the host's (negative: behind). */
  let wallOffset = 0;
  let portsMade = 0;
  const sockets: FakeSocket[] = [];
  const timers: Array<{ run: () => void; ms: number; cancelled: boolean }> = [];
  const logs: string[] = [];
  const relay = createScreenRelay({
    ...(guide ? { guide } : {}),
    permissionGuideAvailable,
    automation: {
      epoch: EPOCH,
      portFor: () => {
        portsMade += 1;
        return port.port;
      },
    },
    connect: (url, options?: { readonly headers?: Record<string, string> }) => {
      const socket = new FakeSocket(url, options?.headers);
      sockets.push(socket);
      return socket;
    },
    machine: "mac",
    log: (line) => logs.push(line),
    now: () => clock + wallOffset,
    monotonic: () => clock,
    setTimer: (run, ms) => {
      const timer = { run, ms, cancelled: false };
      timers.push(timer);
      return timer;
    },
    clearTimer: (timer) => {
      (timer as { cancelled: boolean }).cancelled = true;
    },
    retryMs: { min: 100, max: 1_000 },
  });
  const attach = (ownerMetadata = false) => {
    relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "ui-token", credential: CREDENTIAL });
    const socket = sockets.at(-1)!;
    socket.onopen?.({});
    socket.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true, ...(ownerMetadata ? { screenRelayOwnerMetadata: true } : {}) });
    const frame = socket.sent.at(-1)!;
    socket.receive({ type: "command_result", reqId: frame["reqId"], ok: true });
    return socket;
  };
  return { relay, sockets, timers, logs, port, attach, advance: (ms: number) => (clock += ms), now: () => clock, portsMade: () => portsMade, setWallOffset: (ms: number) => (wallOffset = ms) };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

test("only a packaged macOS app advertises the guide capability", () => {
  for (const [platform, packaged, expected] of [["darwin", true, true], ["darwin", false, false], ["linux", true, false]] as const) {
    const h = harness(fakePort(), undefined, packagedGuideAvailable(platform, packaged));
    const socket = h.attach();
    const attach = socket.sent.find((f) => f.type === "desktop_screen_attach")!;
    assert.deepEqual(attach.capabilities, expected ? ["blocked_browser_hosts", "browser_capture_redaction", "permission_guide"] : ["blocked_browser_hosts", "browser_capture_redaction"]);
    h.relay.stop();
  }
});

test("guide frames map outcomes, deadlines, repeats and close", async () => {
  const calls: unknown[][] = [];
  const closed: string[] = [];
  let answer: Awaited<ReturnType<NonNullable<ScreenRelayDeps["guide"]>["showPermissionGuide"]>> = { shown: true };
  const h = harness(fakePort(), { async showPermissionGuide(...args) { calls.push(args); return answer; }, closePermissionGuide(id) { closed.push(id); } });
  const socket = h.attach();
  const guideId = (label: string) => `${EPOCH}.host0123456789abcdef-1:${["shown", "granted", "unsupported", "not_authorized", "unavailable", "expired", "unknown"].indexOf(label) + 1}`;
  const frame = (id: string, permission = "accessibility", budgetMs = 5000) => ({ type: "show_permission_guide", id: guideId(id), permission, budgetMs, deadlineAtMs: 6000, target: { bundlePath: "/App.app/Contents/Helpers/Helper.app", name: "Helper" } });
  socket.receive(frame("shown")); await settle();
  assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "shown" });
  assert.deepEqual(calls[0]?.slice(0, 3), [guideId("shown"), "accessibility", "host"]);
  assert.deepEqual((calls[0]?.[3] as { target: unknown }).target, { bundlePath: "/App.app/Contents/Helpers/Helper.app", name: "Helper" });
  socket.receive(frame("shown")); await settle(); assert.equal(calls.length, 1);
  assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "shown" });
  answer = { already_granted: true }; socket.receive(frame("granted", "screen_recording")); await settle();
  assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "already_granted" }); assert.equal(calls[1]?.[1], "screen-recording");
  for (const reason of ["unsupported", "not_authorized", "unavailable"] as const) {
    answer = { refused: true, reason }; socket.receive(frame(reason)); await settle();
    assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason, nothingSent: true });
  }
  const count = calls.length;
  socket.receive(frame("expired", "accessibility", 0)); await settle();
  assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "expired", nothingSent: true });
  socket.receive(frame("unknown", "future")); await settle();
  assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "unsupported", nothingSent: true });
  assert.equal(calls.length, count);
  socket.receive({ type: "close_permission_guide", id: guideId("shown") }); assert.deepEqual(closed, [guideId("shown")]);
  h.relay.stop();
});

test("connectRelayWebSocket sends Authorization Bearer header on upgrade without ?token= on the wire", async () => {
  let receivedUrl: string | undefined;
  let receivedAuth: string | undefined;
  const server = createServer();
  const upgraded = new Promise<void>((resolve) => {
    server.on("upgrade", (req, sock) => {
      receivedUrl = req.url;
      receivedAuth = req.headers.authorization;
      sock.destroy();
      resolve();
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address === "object");

  const port = fakePort();
  const relay = createScreenRelay({
    permissionGuideAvailable: false,
    automation: { epoch: EPOCH, portFor: () => port.port },
    connect: connectRelayWebSocket,
    machine: "mac",
    log: () => undefined,
    retryMs: { min: 60_000, max: 60_000 },
  });

  try {
    relay.update({
      wsUrl: `ws://127.0.0.1:${address.port}/ws?token=must-be-stripped`,
      token: "relay-wire-token",
      credential: CREDENTIAL,
    });
    await upgraded;
    assert.equal(receivedUrl, "/ws");
    assert.equal(receivedUrl?.includes("token"), false);
    assert.equal(receivedAuth, "Bearer relay-wire-token");
  } finally {
    relay.stop();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

test("attaches with the credential, epoch and version over the UI token header (never ?token=), and answers pings", () => {
  const h = harness();
  h.relay.update({ wsUrl: "ws://127.0.0.1:3873/ws?token=stale-query-tok", token: "ui-token", credential: CREDENTIAL });
  const socket = h.sockets[0]!;
  const parsed = new URL(socket.url);
  assert.equal(parsed.searchParams.get("token"), null);
  assert.equal(socket.url.includes("ui-token"), false);
  assert.equal(socket.url.includes("stale-query-tok"), false);
  assert.equal(socket.headers?.["Authorization"], "Bearer ui-token");
  socket.onopen?.({});
  assert.deepEqual(socket.sent[0], { type: "subscribe_host_status", subId: "screen-relay-status" }, "the credential waits for the host's capability");
  socket.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true });
  const attach = socket.sent[1]!;
  assert.deepEqual(
    { ...attach, reqId: undefined },
    { type: "desktop_screen_attach", reqId: undefined, version: 2, epoch: EPOCH, relayCredential: CREDENTIAL, machine: "mac", capabilities: ["blocked_browser_hosts", "browser_capture_redaction"] },
  );
  assert.equal(h.relay.attached, false);
  socket.receive({ type: "command_result", reqId: attach["reqId"], ok: true });
  assert.equal(h.relay.attached, true);
  socket.receive({ type: "ping", at: "x" });
  assert.equal(socket.sent.at(-1)!["type"], "pong");
  assert.ok(h.logs.every((line) => !line.includes(CREDENTIAL)));
});

test("each op reaches the port with the host's request id, and replies map its answer", async () => {
  const h = harness();
  const socket = h.attach();
  const request = (op: Record<string, unknown>, id = ID) =>
    socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: op });
  request({ op: "open", url: "http://localhost:3000" });
  request({ op: "navigate", tabRef: REF, url: "http://localhost:3000/b" }, `${EPOCH}.host0123456789abcdef-1:2`);
  request({ op: "history", tabRef: REF, direction: "back" }, `${EPOCH}.host0123456789abcdef-1:3`);
  request({ op: "observe", tabRef: REF, limits: { elements: 10 } }, `${EPOCH}.host0123456789abcdef-1:4`);
  request({ op: "logs", tabRef: REF, since: 3 }, `${EPOCH}.host0123456789abcdef-1:5`);
  request({ op: "close", tabRef: REF }, `${EPOCH}.host0123456789abcdef-1:6`);
  request({ op: "receipt", requestId: ID }, `${EPOCH}.host0123456789abcdef-1:7`);
  request({ op: "teleport" }, `${EPOCH}.host0123456789abcdef-1:8`);
  await settle();
  const replies = Object.fromEntries(socket.sent.filter((f) => f["type"] === "screen_tab_reply").map((f) => [f["id"], f["outcome"]]));
  assert.deepEqual(replies[ID], {
    kind: "ok",
    tabRef: REF,
    value: { _verification: { verdict: "confirmed", evidence: ["observed:tab_opened"] } },
  });
  assert.deepEqual(replies[`${EPOCH}.host0123456789abcdef-1:6`], {
    kind: "ok",
    receipt: { kind: "dispatched", requestId: `${EPOCH}.host0123456789abcdef-1:6` },
    value: { _verification: { verdict: "confirmed", evidence: ["observed:tab_closed"] } },
  });
  assert.deepEqual(replies[`${EPOCH}.host0123456789abcdef-1:2`], { kind: "ok", receipt: { kind: "dispatched", requestId: `${EPOCH}.host0123456789abcdef-1:2` } });
  assert.deepEqual((replies[`${EPOCH}.host0123456789abcdef-1:4`] as { value: Record<string, unknown> }).value["delivery"], undefined, "delivery stays on the desktop");
  assert.equal((replies[`${EPOCH}.host0123456789abcdef-1:5`] as { value: { next: number } }).value.next, 3);
  assert.deepEqual(replies[`${EPOCH}.host0123456789abcdef-1:7`], { kind: "unknown", reason: "not_in_ledger" });
  assert.deepEqual(replies[`${EPOCH}.host0123456789abcdef-1:8`], { kind: "refused", reason: "unsupported_op" });
  const calls = h.port.calls.map(([name, args]) => [name, name === "open" ? (args[0] as { requestId: string }).requestId : args[0]]);
  assert.deepEqual(calls.slice(0, 3), [
    ["open", ID],
    ["navigate", `${EPOCH}.host0123456789abcdef-1:2`],
    ["history", `${EPOCH}.host0123456789abcdef-1:3`],
  ]);
  assert.deepEqual(h.port.calls.find(([name]) => name === "observe")![1][1], { limits: { maxElements: 10 } });
});

test("a request past its budget is refused expired and never reaches the port", async () => {
  const port = fakePort();
  let clock = 0;
  const outcome = await serveRequest(port.port, ID, { op: "navigate", tabRef: REF, url: "http://x.test" }, 100, () => (clock += 150));
  assert.deepEqual(outcome, { kind: "refused", reason: "expired" });
  const zero = await serveRequest(port.port, ID, { op: "open", url: "http://x.test" }, 0, () => 0);
  assert.deepEqual(zero, { kind: "refused", reason: "expired" });
  assert.equal(port.calls.length, 0);
  // Through the relay: budgetMs 0 is expired too.
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 0, deadlineAtMs: 6_000, request: { op: "open", url: "http://x.test" } });
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" });
  assert.equal(h.port.calls.length, 0);
});

test("a throw after dispatch is unknown for effects and refused for reads", async () => {
  const boom = async () => {
    throw new Error("gone");
  };
  const port = fakePort({ navigate: boom, observe: boom } as Partial<AutomationPort>);
  const effect = await serveRequest(port.port, ID, { op: "navigate", tabRef: REF, url: "http://x.test" }, 10_000, () => 0);
  assert.deepEqual(effect, { kind: "unknown", reason: "lost_channel" });
  const read = await serveRequest(port.port, ID, { op: "observe", tabRef: REF }, 10_000, () => 0);
  assert.deepEqual(read, { kind: "refused", reason: "unavailable" });
});

test("state and lease_lost events go to the host only while attached", () => {
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  const state: AutomationEvent = {
    kind: "state",
    ref: REF,
    surfaceGeneration: 2,
    controller: "agent",
    nav: { phase: "loaded", canGoBack: true, canGoForward: false },
    reset: "navigated",
  };
  h.port.emit(state);
  h.port.emit({ kind: "lease_lost", ref: REF, leaseId: "l", reason: "tab_closed" });
  const events = socket.sent.filter((f) => f["type"] === "screen_tab_event");
  assert.deepEqual(events, [
    { type: "screen_tab_event", threadKey: "env:t", tabRef: REF, kind: "state", controller: "agent", reset: "navigated", navPhase: "loaded", canGoBack: true, canGoForward: false, surfaceGeneration: 2 },
    { type: "screen_tab_event", threadKey: "env:t", tabRef: REF, kind: "lease_lost" },
  ]);
  assert.equal(eventFrame("env:t", { kind: "overflow", dropped: 1 }), null);
});

test("owner metadata is never sent even when a host advertises support", () => {
  for (const supported of [false, true]) {
    const h = harness();
    const socket = h.attach(supported);
    socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
    h.port.emit({ kind: "state", ref: REF, surfaceGeneration: 1, controller: "agent", title: "Example", url: "https://example.test/", nav: { phase: "loaded", canGoBack: false, canGoForward: false } } as unknown as AutomationEvent);
    const frame = socket.sent.findLast((item) => item.type === "screen_tab_event")!;
    assert.equal(frame.title, undefined);
    assert.equal(frame.url, undefined);
  }
});

test("a non-owner state update is not sent to the relay", () => {
  const event: AutomationEvent = { kind: "state", ref: REF, surfaceGeneration: 1, controller: "human", nav: { phase: "idle", canGoBack: false, canGoForward: false }, ownerReport: false };
  assert.equal(eventFrame("env:t", event), null);
});

test("a lost connection disposes its ports and reconnects with backoff", () => {
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  assert.equal(h.port.listeners.size, 1);
  socket.onclose?.({});
  assert.equal(h.relay.attached, false);
  assert.equal(h.port.disposed(), true);
  assert.equal(h.port.listeners.size, 0);
  assert.equal(h.timers.at(-1)!.ms, 100);
  h.timers.at(-1)!.run();
  assert.equal(h.sockets.length, 2);
  h.sockets[1]!.onclose?.({});
  assert.equal(h.timers.at(-1)!.ms, 200, "backoff doubles");
});

test("a refused attach waits for the next host start: no retry loop, one log line", () => {
  const h = harness();
  const target = { wsUrl: "ws://127.0.0.1:3873/ws", token: "t", credential: CREDENTIAL };
  h.relay.update(target);
  h.sockets[0]!.onopen?.({});
  h.sockets[0]!.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true });
  h.sockets[0]!.receive({ type: "command_result", reqId: h.sockets[0]!.sent[1]!["reqId"], ok: false, error: { reason: "not_available" } });
  assert.equal(h.sockets[0]!.closed, true);
  assert.equal(h.timers.filter((t) => !t.cancelled).length, 0, "the relay switched off on the host: no retry timer");
  for (let i = 0; i < 3; i += 1) h.relay.update(target);
  assert.equal(h.sockets.length, 1, "the same host start is not asked again");
  assert.deepEqual(h.logs, ["screen relay: the host refused the attach (not_available); waiting for the next host start"]);
  h.relay.update({ ...target, token: "t2", credential: "D".repeat(43) });
  assert.equal(h.sockets.length, 2, "a new host start attaches again");
  h.sockets[1]!.onopen?.({});
  h.sockets[1]!.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true });
  h.sockets[1]!.receive({ type: "command_result", reqId: h.sockets[1]!.sent[1]!["reqId"], ok: false, error: { reason: "<script>evil" } });
  assert.equal(h.logs.at(-1), "screen relay: the host refused the attach (refused); waiting for the next host start");
});

test("a frame read after the host's absolute deadline is expired even with budget left, and the id stays expired", async () => {
  const h = harness();
  const socket = h.attach();
  const late = { type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: h.now() - 1, request: { op: "navigate", tabRef: REF, url: "http://x.test" } };
  socket.receive(late);
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" });
  socket.receive({ ...late, deadlineAtMs: h.now() + 5_000 });
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" }, "a replay with a fresh budget stays expired");
  socket.receive({ ...late, deadlineAtMs: undefined });
  await settle();
  assert.equal(h.port.calls.length, 0, "nothing reached the port");
});

test("navigate and history carry the deadline down to the port", async () => {
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 2_000, deadlineAtMs: 3_000, request: { op: "navigate", tabRef: REF, url: "http://x.test" } });
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: `${EPOCH}.host0123456789abcdef-1:2`, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: h.now() + 1_000, request: { op: "history", tabRef: REF, direction: "back" } });
  await settle();
  assert.deepEqual(h.port.calls.find(([name]) => name === "navigate")![1][3], { deadlineAt: h.now() + 2_000 }, "arrival + budget when that is earlier");
  assert.deepEqual(h.port.calls.find(([name]) => name === "history")![1][3], { deadlineAt: h.now() + 1_000 }, "the host's deadline when that is earlier");
});

test("an overflowed subscription closes and reconnects before creating a fresh port", async () => {
  const h = harness();
  const socket = h.attach();
  const observe = (n: number) =>
    socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: `${EPOCH}.host0123456789abcdef-1:${n}`, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  observe(1);
  assert.equal(h.portsMade(), 1);
  h.port.emit({ kind: "overflow", dropped: 2 });
  await settle();
  assert.equal(h.port.disposed(), true);
  assert.equal(socket.closed, true);
  assert.equal(socket.sent.filter((f) => f["type"] === "screen_tab_event").length, 0, "the overflow notice stays on the desktop");
  h.timers.find((timer) => !timer.cancelled)!.run();
  const next = h.sockets.at(-1)!;
  next.onopen?.({});
  next.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true });
  next.receive({ type: "command_result", reqId: next.sent.at(-1)!["reqId"], ok: true });
  next.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: `${EPOCH}.host0123456789abcdef-1:2`, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  assert.equal(h.portsMade(), 2, "the next request subscribes afresh");
});

test("overflow fences the host's ownership by closing the relay", async () => {
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  h.port.emit({ kind: "overflow", dropped: 1 });
  await settle();
  assert.equal(socket.closed, true);
});

test("a failed state send closes the relay so the host loses ownership evidence", async () => {
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  await settle();
  socket.send = () => { throw new Error("closed"); };
  h.port.emit({ kind: "state", ref: REF, surfaceGeneration: 1, controller: "human", nav: { phase: "idle", canGoBack: false, canGoForward: false } });
  assert.equal(socket.closed, true);
});

test("no capability, no credential: a host without host_status.screenRelay never gets the attach", () => {
  const h = harness();
  h.relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "t", credential: CREDENTIAL });
  const socket = h.sockets[0]!;
  socket.onopen?.({});
  socket.receive({ type: "host_status", subId: "screen-relay-status", keepAwakeWhileAgentsWork: true });
  assert.ok(socket.sent.every((f) => f["type"] !== "desktop_screen_attach"));
  assert.equal(socket.closed, true);
  assert.deepEqual(h.logs, ["screen relay: this host does not serve the screen relay; waiting for the next host start"]);
  h.relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "t", credential: CREDENTIAL });
  assert.equal(h.sockets.length, 1, "not asked again until the next host start");
});

test("a desktop clock behind the host's fails closed; the deadline runs on the monotonic clock from arrival", async () => {
  const h = harness();
  const socket = h.attach();
  const frame = (id: string, at: number) => ({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id, threadKey: "env:t", budgetMs: 1_000, deadlineAtMs: at, request: { op: "navigate", tabRef: REF, url: "http://x.test" } });
  // This wall clock 10 s behind the host's: the host's deadline looks 11 s away with a 1 s budget.
  h.setWallOffset(-10_000);
  socket.receive(frame(ID, 1_000 + 1_000));
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" });
  assert.equal(h.port.calls.length, 0);
  // Clocks agree: the port gets arrival (monotonic) + the budget, whatever the wall clock does afterwards.
  h.setWallOffset(0);
  const second = `${EPOCH}.host0123456789abcdef-1:2`;
  socket.receive(frame(second, h.now() + 1_000));
  h.setWallOffset(-60_000);
  await settle();
  assert.deepEqual(h.port.calls.find(([name]) => name === "navigate")![1][3], { deadlineAt: h.now() + 1_000 });
});

test("expired ids stay expired after the remembered set is trimmed (a floor per host start)", async () => {
  const h = harness();
  const socket = h.attach();
  const idOf = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;
  for (let n = 1; n <= 4_097; n += 1)
    socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: idOf(n), threadKey: "env:t", budgetMs: 0, deadlineAtMs: 0, request: { op: "open", url: "http://x.test" } });
  await settle();
  const replay = (id: string) => socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: h.now() + 5_000, request: { op: "open", url: "http://x.test" } });
  replay(idOf(1));
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" }, "the trimmed id is below the floor");
  assert.equal(h.port.calls.length, 0);
  replay(idOf(5_000));
  await settle();
  assert.deepEqual(
    socket.sent.at(-1)!["outcome"],
    { kind: "ok", tabRef: REF, value: { _verification: { verdict: "confirmed", evidence: ["observed:tab_opened"] } } },
    "a new id above the floor is served",
  );
  replay("not-an-id");
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" }, "an unreadable id fails closed");
});

test("open and close carry the deadline down to the port", async () => {
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "open", url: "http://x.test" } });
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: `${EPOCH}.host0123456789abcdef-1:2`, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "close", tabRef: REF } });
  await settle();
  assert.equal((h.port.calls.find(([name]) => name === "open")![1][0] as { deadlineAt?: number }).deadlineAt, 6_000);
  assert.deepEqual(h.port.calls.find(([name]) => name === "close")![1][2], { deadlineAt: 6_000 });
});

test("requests before the attach is confirmed are refused, and stop closes everything", async () => {
  const h = harness();
  h.relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "t", credential: CREDENTIAL });
  const socket = h.sockets[0]!;
  socket.onopen?.({});
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "open", url: "http://x.test" } });
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "not_authorized" });
  assert.equal(h.port.calls.length, 0);
  h.relay.stop();
  assert.equal(socket.closed, true);
  h.relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "x", credential: CREDENTIAL });
  assert.equal(h.sockets.length, 1, "nothing reconnects after stop");
});

test("guide expiration during controller work replies expired", async () => {
  let h: ReturnType<typeof harness>;
  h = harness(fakePort(), { async showPermissionGuide(_id, _permission, _source, options) { h.advance(5001); return options.expired() ? { refused: true, reason: "expired" } : { shown: true }; }, closePermissionGuide() {} });
  const socket = h.attach();
  socket.receive({ type: "show_permission_guide", id: ID, budgetMs: 5000, deadlineAtMs: 6000, permission: "accessibility", target: { bundlePath: "/App.app", name: "App" } });
  await settle(); assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "expired", nothingSent: true }); h.relay.stop();
});

test("guide replay floor and disconnect discard stale replies", async () => {
  let shows = 0; const closed: string[] = [];
  const h = harness(fakePort(), { async showPermissionGuide() { shows++; return { shown: true }; }, closePermissionGuide(id) { closed.push(id); } });
  let socket = h.attach();
  const id = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;
  const request = (n: number) => socket.receive({ type: "show_permission_guide", id: id(n), budgetMs: 5000, deadlineAtMs: 6000, permission: "accessibility", target: { bundlePath: "/App.app", name: "App" } });
  for (let n = 1; n <= 65; n++) request(n);
  await settle(); assert.equal(shows, 65);
  request(1); await settle(); assert.equal(shows, 65); assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "expired", nothingSent: true });
  socket.onclose?.({}); assert.ok(closed.includes(id(65)));
  h.timers.at(-1)!.run(); socket = h.sockets.at(-1)!; socket.onopen?.({}); socket.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true }); socket.receive({ type: "command_result", reqId: socket.sent.at(-1)?.reqId, ok: true }); request(65); await settle(); assert.equal(shows, 66);
  h.relay.update({ wsUrl: "ws://127.0.0.1:3874/ws", token: "other", credential: CREDENTIAL });
  socket = h.sockets.at(-1)!; socket.onopen?.({}); socket.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true }); socket.receive({ type: "command_result", reqId: socket.sent.at(-1)?.reqId, ok: true });
  request(65); await settle(); assert.equal(shows, 67); h.relay.stop();
});

test("unadvertised guide is refused before controller dispatch", async () => {
  let calls = 0; const h = harness(fakePort(), { async showPermissionGuide() { calls++; return { shown: true }; }, closePermissionGuide() {} }, false);
  const socket = h.attach(); socket.receive({ type: "show_permission_guide", id: ID, budgetMs: 5000, deadlineAtMs: 6000, permission: "accessibility", target: { bundlePath: "/App.app", name: "App" } });
  await settle(); assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "unsupported", nothingSent: true }); assert.equal(calls, 0); h.relay.stop();
});

test("guide rejects targets outside the C5-44 schema", async () => {
  let calls = 0; const h = harness(fakePort(), { async showPermissionGuide() { calls++; return { shown: true }; }, closePermissionGuide() {} });
  const socket = h.attach();
  const invalid = [
    { bundlePath: "relative.app", name: "App" }, { bundlePath: "/App", name: "App" },
    { bundlePath: `/${"a".repeat(4093)}.app`, name: "App" }, { bundlePath: "/App.app", name: "" },
    { bundlePath: "/App.app", name: "a".repeat(129) }, { bundlePath: "/App.app", name: " App" },
    { bundlePath: "/App.app", name: "App " }, { bundlePath: "/App.app", name: "App\nName" },
    { bundlePath: "/App.app", name: "App\u0085Name" }, { bundlePath: "/App.app", name: "App\u2028Name" },
  ];
  for (const [index, target] of invalid.entries()) {
    socket.receive({ type: "show_permission_guide", id: `${EPOCH}.host0123456789abcdef-1:${index + 1}`, budgetMs: 5000, deadlineAtMs: 6000, permission: "accessibility", target });
    await settle(); assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "not_authorized", nothingSent: true }, JSON.stringify(target));
  }
  assert.equal(calls, 0); h.relay.stop();
});

test("guide refuses unknown target fields as unsupported", async () => {
  let calls = 0;
  const h = harness(fakePort(), { async showPermissionGuide() { calls++; return { shown: true }; }, closePermissionGuide() {} });
  const socket = h.attach();
  socket.receive({ type: "show_permission_guide", id: ID, budgetMs: 5000, deadlineAtMs: 6000, permission: "accessibility", target: { bundlePath: "/App.app", name: "App", extra: true } });
  await settle();
  assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "unsupported", nothingSent: true });
  assert.equal(calls, 0);
  h.relay.stop();
});

test("S2-02 & S2-04: serveRequest forwards observe filters and parses logs since timestamps/ISO", async () => {
  const port = fakePort();
  await serveRequest(
    port.port,
    ID,
    { op: "observe", tabRef: REF, limits: { elements: 20 }, interactiveOnly: true, fullPage: false, scope: "#main" },
    10_000,
    () => 0,
  );
  assert.deepEqual(port.calls.find(([n]) => n === "observe")?.[1][1], {
    limits: { maxElements: 20 },
    interactiveOnly: true,
    fullPage: false,
    scope: "#main",
  });

  const iso = "2026-12-01T10:00:00.000Z";
  await serveRequest(port.port, ID, { op: "logs", tabRef: REF, since: iso }, 10_000, () => 0);
  assert.deepEqual(port.calls.at(-1)?.[1][1], { sinceTimestampMs: Date.parse(iso) });

  await serveRequest(port.port, ID, { op: "logs", tabRef: REF, since: 1_750_000_000_000 }, 10_000, () => 0);
  assert.deepEqual(port.calls.at(-1)?.[1][1], { sinceTimestampMs: 1_750_000_000_000 });

  assert.deepEqual(
    await serveRequest(port.port, ID, { op: "logs", tabRef: REF, since: "not-iso" }, 10_000, () => 0),
    { kind: "refused", reason: "params_not_allowed" },
  );

  // Throw-after-dispatch for new S2-01 ops: fetch is read (refused), fill_* are effecting (unknown)
  const boom = async () => {
    throw new Error("boom");
  };
  const throwing = fakePort({
    fetchInTab: boom,
    fillSecret: boom,
    fillLogin: boom,
    fillCard: boom,
  } as unknown as Partial<AutomationPort>);
  assert.deepEqual(
    await serveRequest(throwing.port, ID, { op: "fetch", tabRef: REF, url: "https://x.test" }, 10_000, () => 0),
    { kind: "refused", reason: "unavailable" },
  );
  for (const op of [
    { op: "fill_secret", tabRef: REF, origin: "https://x.test", value: "sec" },
    { op: "fill_login", tabRef: REF, origin: "https://x.test", password: "pw" },
    { op: "fill_card", tabRef: REF, origin: "https://x.test", number: "4242" },
  ]) {
    assert.deepEqual(await serveRequest(throwing.port, ID, op, 10_000, () => 0), { kind: "unknown", reason: "lost_channel" }, op.op);
  }
});

test("BD-213 & diff observe: open/close/evaluate verification and observe({ selector, diff: true })", async () => {
  let probeUrl = "u1";
  let probeGen = 1;
  let observeCall = 0;
  const port = fakePort({
    async actionProbe() {
      return { urlHash: probeUrl, surfaceGeneration: probeGen, navPhase: "loaded" };
    },
    async evaluate(requestId: string, _ref: AgentTabRef, expr: string) {
      if (expr.includes("submit")) {
        probeUrl = "u2";
        probeGen = 2;
      }
      return { receipt: { kind: "dispatched", requestId, ref: REF, at: 1 }, result: "ok" };
    },
    async observe(ref: AgentTabRef, options?: unknown) {
      port.calls.push(["observe", [ref, options]]);
      observeCall += 1;
      return {
        version: 1,
        ref,
        surfaceGeneration: observeCall,
        url: "https://grid.example/",
        title: "Grid",
        frames: [{ frameId: "F0", parentFrameId: null, url: "https://grid.example/" }],
        elements:
          observeCall === 1
            ? [
                { frameId: "F0", backendNodeId: 10, parentBackendNodeId: null, role: "region", name: "Header" },
                { frameId: "F0", backendNodeId: 11, parentBackendNodeId: 10, role: "button", name: "Sort" },
              ]
            : [
                { frameId: "F0", backendNodeId: 10, parentBackendNodeId: null, role: "region", name: "Header" },
                { frameId: "F0", backendNodeId: 11, parentBackendNodeId: 10, role: "button", name: "Sort", states: ["pressed"] },
                { frameId: "F0", backendNodeId: 12, parentBackendNodeId: 10, role: "text", text: "Sorted ASC" },
              ],
        truncated: false,
        omitted: { total: 0, byReason: {} },
        limits: { maxElements: 4096, maxFrames: 256, maxSelected: 64, maxTextChars: 100000, maxNameChars: 1024, maxRunChars: 4096, maxUrlChars: 8192 },
        delivery: { private: true },
      };
    },
  } as unknown as Partial<AutomationPort>);

  // open & close carry honest confirmed verification
  const opened = await serveRequest(port.port, ID, { op: "open", url: "https://grid.example/" }, 10_000, () => 0);
  assert.deepEqual(opened, {
    kind: "ok",
    tabRef: REF,
    value: { _verification: { verdict: "confirmed", evidence: ["observed:tab_opened"] } },
  });

  // evaluate that causes no change stays unverifiable (never fabricates confirmation)
  const readOnlyEval = await serveRequest(
    port.port,
    `${EPOCH}.host0123456789abcdef-1:2`,
    { op: "evaluate", tabRef: REF, expression: "document.title" },
    10_000,
    () => 0,
  );
  assert.equal(readOnlyEval.kind, "ok");
  assert.equal((readOnlyEval.value as Record<string, unknown>)["_verification"], undefined);

  // evaluate that causes navigation attaches honest confirmed verification
  const mutatingEval = await serveRequest(
    port.port,
    `${EPOCH}.host0123456789abcdef-1:3`,
    { op: "evaluate", tabRef: REF, expression: "form.submit()" },
    10_000,
    () => 0,
  );
  assert.equal(mutatingEval.kind, "ok");
  assert.deepEqual((mutatingEval.value as Record<string, unknown>)["_verification"], {
    verdict: "confirmed",
    evidence: ["observed:url_changed", "observed:navigation"],
  });

  // observe({ selector }) forwards selector as scope
  const obs1 = await serveRequest(
    port.port,
    `${EPOCH}.host0123456789abcdef-1:4`,
    { op: "observe", tabRef: REF, selector: ".ag-header" },
    10_000,
    () => 0,
  );
  assert.equal(obs1.kind, "ok");
  assert.deepEqual(port.calls.find(([n]) => n === "observe")?.[1][1], { scope: ".ag-header" });

  // observe({ diff: true }) returns compact delta against previous snapshot
  const obs2 = await serveRequest(
    port.port,
    `${EPOCH}.host0123456789abcdef-1:5`,
    { op: "observe", tabRef: REF, diff: true },
    10_000,
    () => 0,
  );
  assert.equal(obs2.kind, "ok");
  const diffVal = obs2.value as { elements: Array<{ backendNodeId: number }>; diff: { full: boolean; unchangedCount: number; lines: string[] } };
  assert.equal(diffVal.diff.full, false);
  assert.equal(diffVal.diff.unchangedCount, 1);
  assert.deepEqual(diffVal.elements.map((e) => e.backendNodeId), [12, 11]);

  // close confirms observed:tab_closed
  const closed = await serveRequest(
    port.port,
    `${EPOCH}.host0123456789abcdef-1:6`,
    { op: "close", tabRef: REF },
    10_000,
    () => 0,
  );
  assert.deepEqual(closed, {
    kind: "ok",
    receipt: { kind: "dispatched", requestId: `${EPOCH}.host0123456789abcdef-1:6` },
    value: { _verification: { verdict: "confirmed", evidence: ["observed:tab_closed"] } },
  });
});

test("6A-4: ScreenRelay refuses the removed list_popups and adopt_popup ops without touching the port", async () => {
  // Popups are ordinary `<openerTabId>:popup:<n>` tabs reached through list_tabs / select_tab; the old popup RPCs were
  // never in the host contract, so a request naming them is unsupported even when a port still has such methods.
  const reached: string[] = [];
  const legacy = {
    async listPopups() {
      reached.push("listPopups");
      return { popups: [] };
    },
    async adoptPopup() {
      reached.push("adoptPopup");
      return { kind: "refused", reason: "tab_closed", nothingSent: true, message: "legacy" };
    },
  } as unknown as Partial<AutomationPort>;
  const port = fakePort(legacy);
  for (const [seq, request] of [
    [7, { op: "list_popups", openerTabId: "tab-1" }],
    [8, { op: "adopt_popup", popupTabId: "tab-1:popup:1" }],
  ] as const) {
    const outcome = await serveRequest(port.port, `${EPOCH}.host0123456789abcdef-1:${seq}`, request, 10_000, () => 0);
    assert.deepEqual(outcome, { kind: "refused", reason: "unsupported_op" });
  }
  assert.deepEqual(reached, []);
});

test("Track 6A-2: a request without a valid browser policy is refused and never replaces the installed one", async () => {
  const h = harness(fakePort());
  const socket = h.attach();
  const blocked = { generation: 5, agentAccess: true, blockedBrowserHosts: ["example.com"], captureRedaction: "all" as const };
  socket.receive({ type: "screen_tab_request", browserPolicy: blocked, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  await settle();
  const missing = `${EPOCH}.host0123456789abcdef-1:2`;
  socket.receive({ type: "screen_tab_request", id: missing, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  await settle();
  assert.deepEqual(socket.sent.find((f) => f.type === "screen_tab_reply" && f.id === missing)?.outcome, { kind: "refused", reason: "params_not_allowed" });
  const older = `${EPOCH}.host0123456789abcdef-1:3`;
  socket.receive({ type: "screen_tab_request", browserPolicy: { generation: 4, agentAccess: true, blockedBrowserHosts: [] }, id: older, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  await settle();
  assert.deepEqual(agentBrowserPolicy(), blocked, "an older generation never loosens the installed policy");
  assert.equal(checkAgentEgressUrl("https://www.example.com/").allowed, false);
  h.relay.stop();
  resetAgentBrowserPolicyFloor();
  installAgentBrowserPolicy(OPEN_POLICY);
});

test("Track 6A-2: a policy push applies at once and closes agent tabs it no longer allows", async () => {
  const tabs = [
    { tabId: "a", url: "https://news.example.com/", title: "A", loading: false },
    { tabId: "b", url: "https://other.org/", title: "B", loading: false },
  ];
  const port = fakePort({
    listTabs: async () => ({ tabs }),
    selectTab: async (query: { tabId?: string }) => ({ tabRef: { ...REF, tabId: query.tabId ?? "" }, owner: "agent", url: "", title: "" }),
  } as unknown as Partial<AutomationPort>);
  const h = harness(port);
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: { generation: 1, agentAccess: true, blockedBrowserHosts: [] }, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  await settle();
  socket.receive({ type: "screen_browser_policy", policy: { generation: 2, agentAccess: true, blockedBrowserHosts: ["example.com"] } });
  assert.equal(checkAgentEgressUrl("https://news.example.com/").allowed, false, "installed before any tab is touched");
  for (let i = 0; i < 5; i += 1) await settle();
  const closed = port.calls.filter(([name]) => name === "close").map(([, args]) => (args[1] as AgentTabRef).tabId);
  assert.deepEqual(closed, ["a"]);
  socket.receive({ type: "screen_browser_policy", policy: { generation: 3, agentAccess: false, blockedBrowserHosts: ["example.com"] } });
  for (let i = 0; i < 5; i += 1) await settle();
  assert.deepEqual(port.calls.filter(([name]) => name === "close").map(([, args]) => (args[1] as AgentTabRef).tabId), ["a", "a", "b"]);
  assert.equal(checkAgentEgressUrl("https://other.org/").allowed, false);
  h.relay.stop();
  resetAgentBrowserPolicyFloor();
  installAgentBrowserPolicy(OPEN_POLICY);
});

test("ScreenRelay emits deduplicated screen_tab_favicon before screen_tab_reply and re-emits on origin change", async () => {
  const pngA = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  const pngB = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
  let current: { origin: string; dataUrl: string } | null = { origin: "https://github.com", dataUrl: pngA };
  const port = fakePort({
    readTabFavicon: () => current,
  });
  const h = harness(port);
  const socket = h.attach();
  socket.sent.length = 0;

  // First ok request on origin A: emits screen_tab_favicon BEFORE screen_tab_reply.
  socket.receive({
    type: "screen_tab_request",
    browserPolicy: OPEN_POLICY,
    id: `${EPOCH}.host0123456789abcdef-1:10`,
    threadKey: "env:t",
    budgetMs: 5_000,
    deadlineAtMs: 6_000,
    request: { op: "observe", tabRef: REF },
  });
  await settle();
  assert.equal(socket.sent.length, 2);
  assert.deepEqual(socket.sent[0], {
    type: "screen_tab_favicon",
    threadKey: "env:t",
    tabId: REF.tabId,
    origin: "https://github.com",
    dataUrl: pngA,
  });
  assert.equal(socket.sent[1]?.["type"], "screen_tab_reply");

  // Second ok request on same (tabId, origin): deduplicated (only screen_tab_reply sent).
  socket.sent.length = 0;
  socket.receive({
    type: "screen_tab_request",
    browserPolicy: OPEN_POLICY,
    id: `${EPOCH}.host0123456789abcdef-1:11`,
    threadKey: "env:t",
    budgetMs: 5_000,
    deadlineAtMs: 6_000,
    request: { op: "observe", tabRef: REF },
  });
  await settle();
  assert.equal(socket.sent.length, 1);
  assert.equal(socket.sent[0]?.["type"], "screen_tab_reply");

  // Origin changes to subdomain: re-emits screen_tab_favicon before screen_tab_reply.
  current = { origin: "https://gist.github.com", dataUrl: pngB };
  socket.sent.length = 0;
  socket.receive({
    type: "screen_tab_request",
    browserPolicy: OPEN_POLICY,
    id: `${EPOCH}.host0123456789abcdef-1:12`,
    threadKey: "env:t",
    budgetMs: 5_000,
    deadlineAtMs: 6_000,
    request: { op: "observe", tabRef: REF },
  });
  await settle();
  assert.equal(socket.sent.length, 2);
  assert.deepEqual(socket.sent[0], {
    type: "screen_tab_favicon",
    threadKey: "env:t",
    tabId: REF.tabId,
    origin: "https://gist.github.com",
    dataUrl: pngB,
  });
  assert.equal(socket.sent[1]?.["type"], "screen_tab_reply");

  // Non-PNG or oversized dataUrl is never emitted.
  current = { origin: "https://svg.example.com", dataUrl: "data:image/svg+xml;base64,PHN2Zy8+" };
  socket.sent.length = 0;
  socket.receive({
    type: "screen_tab_request",
    browserPolicy: OPEN_POLICY,
    id: `${EPOCH}.host0123456789abcdef-1:13`,
    threadKey: "env:t",
    budgetMs: 5_000,
    deadlineAtMs: 6_000,
    request: { op: "observe", tabRef: REF },
  });
  await settle();
  assert.equal(socket.sent.length, 1);
  assert.equal(socket.sent[0]?.["type"], "screen_tab_reply");
  h.relay.stop();
});

test("query observations validate and preserve the unfiltered diff base", async () => {
  const optionsSeen: unknown[] = [];
  const port = fakePort({
    async observe(ref, options) {
      optionsSeen.push(options);
      const elements = options?.query ? [] : [{ frameId: "f", backendNodeId: 1, parentBackendNodeId: null, role: "button", name: "Save" }];
      return { version: 1, ref, surfaceGeneration: 1, url: "https://example.test/", title: "", frames: [], elements, truncated: false, omitted: { total: 0, byReason: {} }, limits: { maxElements: 10, maxFrames: 10, maxSelected: 10, maxTextChars: 100, maxNameChars: 100, maxRunChars: 100, maxUrlChars: 100 }, delivery: { private: true } } as unknown as Awaited<ReturnType<AutomationPort["observe"]>>;
    },
  });
  const run = (extra: Record<string, unknown>) => serveRequest(port.port, ID, { op: "observe", tabRef: REF, ...extra }, 10_000, () => 0);
  assert.equal((await run({})).kind, "ok");
  assert.equal((await run({ query: { name: "Save" } })).kind, "ok");
  assert.deepEqual(optionsSeen[1], { query: { name: "Save" } });
  const delta = await run({ diff: true });
  assert.equal(delta.kind, "ok");
  assert.equal((delta.value as { diff: { unchangedCount: number } }).diff.unchangedCount, 1);
  for (const query of [{}, { text: " " }, { role: "x".repeat(257) }, { extra: "x" }, [], null]) {
    const answer = await run({ query });
    assert.equal(answer.kind, "refused");
    if (answer.kind === "refused") assert.equal(answer.reason, "params_not_allowed");
  }
  const mixed = await run({ query: { text: "x" }, diff: true });
  assert.equal(mixed.kind, "refused");
  if (mixed.kind === "refused") assert.equal(mixed.reason, "params_not_allowed");
});

test("zombie socket that stops receiving pings/frames is closed, ports disposed, and reconnected", () => {
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  const activeWatchdog = () => h.timers.filter((t) => !t.cancelled && t.ms > 1_000).at(-1);
  const firstWatchdog = activeWatchdog();
  assert.ok(firstWatchdog && firstWatchdog.ms === 90_000, "expected 90 s liveness watchdog");
  // Ping at +50s resets liveness: firing at +90s re-arms for 50s without dropping.
  h.advance(50_000);
  socket.receive({ type: "ping", at: "t1" });
  assert.equal(socket.sent.at(-1)?.["type"], "pong");
  h.advance(40_000);
  firstWatchdog.run();
  assert.equal(h.relay.attached, true);
  assert.equal(socket.closed, false);
  const rearmed = activeWatchdog();
  assert.ok(rearmed && rearmed !== firstWatchdog && rearmed.ms === 50_000);
  // Silence for the remaining 50s (no onclose): zombie detected -> drop, dispose ports, reconnect.
  h.advance(50_000);
  rearmed.run();
  assert.equal(h.relay.attached, false);
  assert.equal(socket.closed, true);
  assert.equal(h.port.disposed(), true);
  assert.ok(h.logs.some((line) => line.includes("silent")));
  const reconnect = h.timers.filter((t) => !t.cancelled).at(-1)!;
  assert.equal(reconnect.ms, 100);
  reconnect.run();
  assert.equal(h.sockets.length, 2);
  h.relay.stop();
});

test("zombie handshake that never opens is aborted after livenessTimeoutMs and retried", () => {
  const h = harness();
  h.relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "ui-token", credential: CREDENTIAL });
  const stuck = h.sockets[0]!;
  const watchdog = h.timers.filter((t) => !t.cancelled).at(-1)!;
  assert.equal(watchdog.ms, 90_000);
  h.advance(90_000);
  watchdog.run();
  assert.equal(stuck.closed, true);
  const reconnect = h.timers.filter((t) => !t.cancelled).at(-1)!;
  assert.equal(reconnect.ms, 100);
  reconnect.run();
  assert.equal(h.sockets.length, 2);
  h.relay.stop();
  const nanTimers: unknown[] = [];
  const nanRelay = createScreenRelay({ automation: { epoch: EPOCH, portFor: () => fakePort().port }, connect: (url) => new FakeSocket(url), machine: "mac", log: () => {}, livenessTimeoutMs: Number.NaN, setTimer: (_fn, ms) => (nanTimers.push(ms), ms), clearTimer: () => {} });
  nanRelay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "ui-token", credential: CREDENTIAL });
  assert.equal(nanTimers.length, 0); nanRelay.stop();
});

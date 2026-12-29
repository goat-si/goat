// Tests for the desktop half of the tab relay (ScreenRelay.ts): wire auth, replay floor, policy push, fencing, liveness.
import { strict as assert } from "node:assert";
import { createServer } from "node:http";
import { test } from "node:test";
import type { AgentTabRef, AutomationEvent, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";
import { connectRelayWebSocket, createScreenRelay, serveRequest, type RelaySocket, type ScreenRelayDeps } from "./ScreenRelay.ts";
import { agentBrowserPolicy, installAgentBrowserPolicy, resetAgentBrowserPolicyFloor } from "../preview/automation/browserPolicy.ts";
import { checkAgentEgressUrl } from "../preview/automation/egressGuard.ts";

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
  let wallOffset = 0;
  const sockets: FakeSocket[] = [];
  const timers: Array<{ run: () => void; ms: number; cancelled: boolean }> = [];
  const logs: string[] = [];
  const relay = createScreenRelay({
    ...(guide ? { guide } : {}),
    permissionGuideAvailable,
    automation: { epoch: EPOCH, portFor: () => port.port },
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
  return { relay, sockets, timers, logs, port, attach, advance: (ms: number) => (clock += ms), now: () => clock, setWallOffset: (ms: number) => (wallOffset = ms) };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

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
    relay.update({ wsUrl: `ws://127.0.0.1:${address.port}/ws?token=must-be-stripped`, token: "relay-wire-token", credential: CREDENTIAL });
    await upgraded;
    assert.equal(receivedUrl, "/ws");
    assert.equal(receivedUrl?.includes("token"), false);
    assert.equal(receivedAuth, "Bearer relay-wire-token");
  } finally {
    relay.stop();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

test("capability/credential gating: no credential without host_status.screenRelay, no ?token= on URL, never logged", () => {
  const h = harness();
  h.relay.update({ wsUrl: "ws://127.0.0.1:3873/ws?token=stale", token: "ui-token", credential: CREDENTIAL });
  const socket = h.sockets[0]!;
  assert.equal(new URL(socket.url).searchParams.get("token"), null);
  assert.equal(socket.headers?.["Authorization"], "Bearer ui-token");
  socket.onopen?.({});
  socket.receive({ type: "host_status", subId: "screen-relay-status", keepAwakeWhileAgentsWork: true });
  assert.ok(socket.sent.every((f) => f["type"] !== "desktop_screen_attach"));
  assert.equal(socket.closed, true);
  assert.ok(h.logs.every((line) => !line.includes(CREDENTIAL)));
  h.relay.stop();
});

test("requests before attach confirmation are refused not_authorized, and stop closes everything", async () => {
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
  assert.equal(h.sockets.length, 1);
});

test("throw after dispatch is unknown for effecting ops (navigate, fill_*) and refused for reads (observe, fetch)", async () => {
  const boom = async () => {
    throw new Error("gone");
  };
  const port = fakePort({ navigate: boom, observe: boom, fetchInTab: boom, fillSecret: boom, fillLogin: boom, fillCard: boom } as unknown as Partial<AutomationPort>);
  assert.deepEqual(await serveRequest(port.port, ID, { op: "navigate", tabRef: REF, url: "http://x.test" }, 10_000, () => 0), { kind: "unknown", reason: "lost_channel" });
  assert.deepEqual(await serveRequest(port.port, ID, { op: "observe", tabRef: REF }, 10_000, () => 0), { kind: "refused", reason: "unavailable" });
  assert.deepEqual(await serveRequest(port.port, ID, { op: "fetch", tabRef: REF, url: "https://x.test" }, 10_000, () => 0), { kind: "refused", reason: "unavailable" });
  for (const op of [
    { op: "fill_secret", tabRef: REF, origin: "https://x.test", value: "sec" },
    { op: "fill_login", tabRef: REF, origin: "https://x.test", password: "pw" },
    { op: "fill_card", tabRef: REF, origin: "https://x.test", number: "4242" },
  ]) {
    assert.deepEqual(await serveRequest(port.port, ID, op, 10_000, () => 0), { kind: "unknown", reason: "lost_channel" }, op.op);
  }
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
    h.relay.stop();
  }
});

test("deadline/clock-skew fail-closed, monotonic deadline, and expired id replay floor", async () => {
  const h = harness();
  const socket = h.attach();
  const frame = (id: string, budgetMs: number, deadlineAtMs: number) => ({
    type: "screen_tab_request", browserPolicy: OPEN_POLICY, id, threadKey: "env:t", budgetMs, deadlineAtMs, request: { op: "navigate", tabRef: REF, url: "http://x.test" },
  });
  // Wall clock 10 s behind host -> fails closed.
  h.setWallOffset(-10_000);
  socket.receive(frame(ID, 1_000, 2_000));
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" });
  // Replay of expired ID with fresh budget stays expired.
  h.setWallOffset(0);
  socket.receive(frame(ID, 5_000, h.now() + 5_000));
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" });
  assert.equal(h.port.calls.length, 0);

  // Remembered expired set trims to a monotonic floor per host start.
  const idOf = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;
  for (let n = 1; n <= 4_097; n += 1) {
    socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: idOf(n), threadKey: "env:t", budgetMs: 0, deadlineAtMs: 0, request: { op: "open", url: "http://x.test" } });
  }
  await settle();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: idOf(1), threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: h.now() + 5_000, request: { op: "open", url: "http://x.test" } });
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" });
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: "not-an-id", threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: h.now() + 5_000, request: { op: "open", url: "http://x.test" } });
  await settle();
  assert.deepEqual(socket.sent.at(-1)!["outcome"], { kind: "refused", reason: "expired" });
  assert.equal(h.port.calls.length, 0);

  // Monotonic deadline survives wall-clock jump after arrival.
  socket.receive(frame(idOf(5_000), 1_000, h.now() + 1_000));
  h.setWallOffset(-60_000);
  await settle();
  assert.deepEqual(h.port.calls.find(([name]) => name === "navigate")![1][3], { deadlineAt: h.now() + 1_000 });
  h.relay.stop();
});

test("overflow and failed state send close the relay to fence host ownership", async () => {
  const h1 = harness();
  const s1 = h1.attach();
  s1.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  h1.port.emit({ kind: "overflow", dropped: 1 });
  await settle();
  assert.equal(s1.closed, true);
  assert.equal(h1.port.disposed(), true);
  h1.relay.stop();

  const h2 = harness();
  const s2 = h2.attach();
  s2.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  await settle();
  s2.send = () => {
    throw new Error("closed");
  };
  h2.port.emit({ kind: "state", ref: REF, surfaceGeneration: 1, controller: "human", nav: { phase: "idle", canGoBack: false, canGoForward: false } });
  assert.equal(s2.closed, true);
  h2.relay.stop();
});

test("guide refuses unadvertised capability, unknown target fields, and targets outside C5-44 schema", async () => {
  let calls = 0;
  const hOff = harness(fakePort(), { async showPermissionGuide() { calls++; return { shown: true }; }, closePermissionGuide() {} }, false);
  const sOff = hOff.attach();
  sOff.receive({ type: "show_permission_guide", id: ID, budgetMs: 5000, deadlineAtMs: 6000, permission: "accessibility", target: { bundlePath: "/App.app", name: "App" } });
  await settle();
  assert.deepEqual(sOff.sent.at(-1)?.outcome, { kind: "refused", reason: "unsupported", nothingSent: true });
  hOff.relay.stop();

  const h = harness(fakePort(), { async showPermissionGuide() { calls++; return { shown: true }; }, closePermissionGuide() {} });
  const socket = h.attach();
  const invalid = [
    { bundlePath: "relative.app", name: "App" }, { bundlePath: "/App", name: "App" },
    { bundlePath: `/${"a".repeat(4093)}.app`, name: "App" }, { bundlePath: "/App.app", name: "" },
    { bundlePath: "/App.app", name: "a".repeat(129) }, { bundlePath: "/App.app", name: " App" },
    { bundlePath: "/App.app", name: "App\nName" }, { bundlePath: "/App.app", name: "App\u2028Name" },
  ];
  for (const [index, target] of invalid.entries()) {
    socket.receive({ type: "show_permission_guide", id: `${EPOCH}.host0123456789abcdef-1:${index + 1}`, budgetMs: 5000, deadlineAtMs: 6000, permission: "accessibility", target });
    await settle();
    assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "not_authorized", nothingSent: true }, JSON.stringify(target));
  }
  socket.receive({ type: "show_permission_guide", id: `${EPOCH}.host0123456789abcdef-1:99`, budgetMs: 5000, deadlineAtMs: 6000, permission: "accessibility", target: { bundlePath: "/App.app", name: "App", extra: true } });
  await settle();
  assert.deepEqual(socket.sent.at(-1)?.outcome, { kind: "refused", reason: "unsupported", nothingSent: true });
  assert.equal(calls, 0);
  h.relay.stop();
});

test("6A-4: ScreenRelay refuses removed list_popups and adopt_popup ops without touching the port", async () => {
  const reached: string[] = [];
  const port = fakePort({
    async listPopups() { reached.push("listPopups"); return { popups: [] }; },
    async adoptPopup() { reached.push("adoptPopup"); return { kind: "refused", reason: "tab_closed", nothingSent: true, message: "legacy" }; },
  } as unknown as Partial<AutomationPort>);
  for (const [seq, request] of [[7, { op: "list_popups", openerTabId: "tab-1" }], [8, { op: "adopt_popup", popupTabId: "tab-1:popup:1" }]] as const) {
    assert.deepEqual(await serveRequest(port.port, `${EPOCH}.host0123456789abcdef-1:${seq}`, request, 10_000, () => 0), { kind: "refused", reason: "unsupported_op" });
  }
  assert.deepEqual(reached, []);
});

test("Track 6A-2: invalid/older policy never loosens installed policy, and policy push closes disallowed tabs immediately", async () => {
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
  try {
    const blocked = { generation: 5, agentAccess: true, blockedBrowserHosts: ["example.com"], captureRedaction: "all" as const };
    socket.receive({ type: "screen_tab_request", browserPolicy: blocked, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
    await settle();
    const missing = `${EPOCH}.host0123456789abcdef-1:2`;
    socket.receive({ type: "screen_tab_request", id: missing, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
    await settle();
    assert.deepEqual(socket.sent.find((f) => f.type === "screen_tab_reply" && f.id === missing)?.outcome, { kind: "refused", reason: "params_not_allowed" });
    socket.receive({ type: "screen_tab_request", browserPolicy: { generation: 4, agentAccess: true, blockedBrowserHosts: [] }, id: `${EPOCH}.host0123456789abcdef-1:3`, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
    await settle();
    assert.deepEqual(agentBrowserPolicy(), blocked);

    socket.receive({ type: "screen_browser_policy", policy: { generation: 6, agentAccess: true, blockedBrowserHosts: ["example.com"] } });
    assert.equal(checkAgentEgressUrl("https://news.example.com/").allowed, false);
    for (let i = 0; i < 5; i += 1) await settle();
    assert.deepEqual(port.calls.filter(([name]) => name === "close").map(([, args]) => (args[1] as AgentTabRef).tabId), ["a"]);
    socket.receive({ type: "screen_browser_policy", policy: { generation: 7, agentAccess: false, blockedBrowserHosts: ["example.com"] } });
    for (let i = 0; i < 5; i += 1) await settle();
    assert.deepEqual(port.calls.filter(([name]) => name === "close").map(([, args]) => (args[1] as AgentTabRef).tabId), ["a", "a", "b"]);
  } finally {
    h.relay.stop();
    resetAgentBrowserPolicyFloor();
    installAgentBrowserPolicy(OPEN_POLICY);
  }
});

test("zombie socket and stuck handshake are aborted by liveness watchdog, ports disposed, and reconnected", () => {
  const h = harness();
  const socket = h.attach();
  socket.receive({ type: "screen_tab_request", browserPolicy: OPEN_POLICY, id: ID, threadKey: "env:t", budgetMs: 5_000, deadlineAtMs: 6_000, request: { op: "observe", tabRef: REF } });
  const activeWatchdog = () => h.timers.filter((t) => !t.cancelled && t.ms > 1_000).at(-1);
  const firstWatchdog = activeWatchdog()!;
  assert.equal(firstWatchdog.ms, 90_000);
  h.advance(50_000);
  socket.receive({ type: "ping", at: "t1" });
  h.advance(40_000);
  firstWatchdog.run();
  assert.equal(h.relay.attached, true);
  const rearmed = activeWatchdog()!;
  assert.equal(rearmed.ms, 50_000);
  h.advance(50_000);
  rearmed.run();
  assert.equal(h.relay.attached, false);
  assert.equal(socket.closed, true);
  assert.equal(h.port.disposed(), true);
  h.timers.filter((t) => !t.cancelled).at(-1)!.run();
  assert.equal(h.sockets.length, 2);
  // Stuck handshake on socket 2 also aborts after 90 s.
  const stuck = h.sockets[1]!;
  const stuckDog = h.timers.filter((t) => !t.cancelled && t.ms === 90_000).at(-1)!;
  h.advance(90_000);
  stuckDog.run();
  assert.equal(stuck.closed, true);
  h.relay.stop();
});

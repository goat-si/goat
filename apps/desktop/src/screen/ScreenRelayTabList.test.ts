// The desktop lists its open agent tabs after it attaches, so the host drops the ones that closed while they were apart.
import { strict as assert } from "node:assert";
import { test, type TestContext } from "node:test";
import type { AutomationEvent, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { flush, harness as portsHarness, id, OTHER, THREAD } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { createScreenRelay, type RelaySocket, type ScreenRelayDeps } from "./ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
type Frame = Record<string, unknown>;

class FakeSocket implements RelaySocket {
  sent: Frame[] = [];
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { readonly data: unknown }) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  send(text: string): void {
    this.sent.push(JSON.parse(text) as Frame);
  }
  close(): void {}
  receive(frame: Frame): void {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
}

const stateEvent = (threadId: string, tabId: string): AutomationEvent => ({
  kind: "state",
  ref: { threadId, tabId, generation: 1 },
  surfaceGeneration: 1,
  controller: "agent",
  nav: { phase: "loaded", canGoBack: false, canGoForward: false },
});

function relayWith(t: TestContext, automation: ScreenRelayDeps["automation"]) {
  const sockets: FakeSocket[] = [];
  const timers: Array<() => void> = [];
  const relay = createScreenRelay({
    automation,
    connect: () => {
      const socket = new FakeSocket();
      sockets.push(socket);
      return socket;
    },
    machine: "mac",
    log: () => undefined,
    setTimer: (run) => timers.push(run),
    clearTimer: () => undefined,
  });
  t.after(() => relay.stop());
  relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "tok", credential: "C".repeat(43) });
  /** Runs the newest connection up to its first attach frame. */
  const attaching = (capUpdate = true): FakeSocket => {
    const socket = sockets.at(-1)!;
    socket.onopen?.({});
    socket.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true, ...(capUpdate ? { screenRelayCapUpdate: true } : {}) });
    return socket;
  };
  const accept = (socket: FakeSocket) => socket.receive({ type: "command_result", reqId: socket.sent.at(-1)!["reqId"], ok: true });
  const reconnect = () => {
    sockets.at(-1)!.onclose?.({});
    timers.at(-1)!();
  };
  return { relay, sockets, attaching, accept, reconnect };
}

/** A fake automation with these open tabs; `emit` is a later event of a thread's port. */
function fakeAutomation(open: Array<{ threadKey: string; event: AutomationEvent }>) {
  const listeners = new Map<string, (event: AutomationEvent) => void>();
  return {
    open,
    emit: (threadKey: string, event: AutomationEvent) => listeners.get(threadKey)?.(event),
    automation: {
      epoch: EPOCH,
      openAgentTabs: () => open,
      portFor: (threadKey: string) =>
        ({
          subscribe: (listener: (event: AutomationEvent) => void) => {
            listeners.set(threadKey, listener);
            return () => listeners.delete(threadKey);
          },
          dispose: () => undefined,
        }) as unknown as AutomationPort,
    },
  };
}

test("a reconnected desktop lists every open agent tab, then says the list is done", (t) => {
  const fake = fakeAutomation([
    { threadKey: "env:a", event: stateEvent("env:a", "tab-1") },
    { threadKey: "env:b", event: stateEvent("env:b", "tab-2") },
  ]);
  const h = relayWith(t, fake.automation);
  for (const round of ["first attach", "after a lost connection"]) {
    const socket = h.attaching();
    assert.deepEqual(socket.sent.at(-1)!["capabilities"], ["blocked_browser_hosts", "browser_capture_redaction", "tab_list"], round);
    h.accept(socket);
    const listed = socket.sent.slice(2);
    assert.deepEqual(
      listed.map((f) => (f["type"] === "screen_tab_event" ? [f["threadKey"], (f["tabRef"] as Frame)["tabId"], f["kind"], f["controller"]] : f["capabilities"])),
      [
        ["env:a", "tab-1", "state", "agent"],
        ["env:b", "tab-2", "state", "agent"],
        ["blocked_browser_hosts", "browser_capture_redaction", "tab_list", "tabs_listed"],
      ],
      round,
    );
    assert.equal(listed.at(-1)!["type"], "desktop_screen_attach");
    h.accept(socket);
    assert.equal(socket.sent.length, 5, "the list is sent once per connection");
    h.reconnect();
  }
});

test("a listed thread is followed from then on, before the host asks anything about it", (t) => {
  const fake = fakeAutomation([{ threadKey: "env:a", event: stateEvent("env:a", "tab-1") }]);
  const h = relayWith(t, fake.automation);
  const socket = h.attaching();
  h.accept(socket);
  h.accept(socket);
  fake.emit("env:a", { ...stateEvent("env:a", "tab-1"), reset: "closed" } as AutomationEvent);
  assert.equal(socket.sent.at(-1)!["type"], "screen_tab_event");
  assert.equal(socket.sent.at(-1)!["reset"], "closed");
});

test("a desktop with no open tab still ends its list", (t) => {
  const h = relayWith(t, fakeAutomation([]).automation);
  const socket = h.attaching();
  h.accept(socket);
  assert.deepEqual(socket.sent.at(-1)!["capabilities"], ["blocked_browser_hosts", "browser_capture_redaction", "tab_list", "tabs_listed"]);
});

test("a host from before in-place capability updates gets no list", (t) => {
  const h = relayWith(t, fakeAutomation([{ threadKey: "env:a", event: stateEvent("env:a", "tab-1") }]).automation);
  const socket = h.attaching(false);
  assert.deepEqual(socket.sent.at(-1)!["capabilities"], ["blocked_browser_hosts", "browser_capture_redaction"]);
  h.accept(socket);
  assert.equal(socket.sent.length, 2, "status subscription and one attach");
});

test("the automation ports name each open agent tab with its current owner, without page text", async (t) => {
  const h = portsHarness();
  t.after(() => h.ports.destroy());
  assert.deepEqual(h.ports.openAgentTabs(), []);
  const opening = h.ports.portFor(THREAD).openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  assert.deepEqual(h.ports.openAgentTabs(), [], "a tab the renderer has not created may never exist");
  const runtime = h.attach(7, { navStatus: { kind: "Success", url: "https://example.com/private", title: "Private" } });
  await opening;
  const [listed, ...rest] = h.ports.openAgentTabs();
  assert.equal(rest.length, 0);
  assert.equal(listed!.threadKey, THREAD);
  assert.notEqual(listed!.threadKey, OTHER);
  assert.deepEqual({ kind: listed!.event.kind, ref: listed!.event.kind === "state" && listed!.event.ref }, { kind: "state", ref: { threadId: THREAD, tabId: runtime, generation: 1 } });
  assert.equal(listed!.event.kind === "state" && listed!.event.controller, "agent");
  assert.ok(!JSON.stringify(listed).includes("rivate"), "no title or URL");
  h.remove(runtime);
  await flush();
  assert.deepEqual(h.ports.openAgentTabs(), [], "a closed tab is not listed");
});

test("a refusal's diagnostic goes only to a host that says it takes one", async (t) => {
  const diagnostic = { rule: "mask_moved", category: "sensitive_field", phase: "verify", elementRole: "field", frameKind: "top" } as const;
  for (const takes of [true, false]) {
    const fake = fakeAutomation([]);
    const portFor = fake.automation.portFor;
    const h = relayWith(t, {
      ...fake.automation,
      portFor: (threadKey: string) =>
        Object.assign(portFor(threadKey), { epoch: EPOCH, capturePng: async () => ({ kind: "refused", reason: "redaction_refused", nothingSent: true, message: "", diagnostic }) }) as unknown as AutomationPort,
    });
    const socket = h.attaching(false);
    if (takes) socket.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true, screenRelayRefusalDiagnostic: true });
    h.accept(socket);
    socket.receive({
      type: "screen_tab_request", id: EPOCH + ".host0123456789abcdef-1:1", threadKey: "env:a", budgetMs: 5_000, deadlineAtMs: Date.now() + 5_000,
      browserPolicy: { generation: 1, agentAccess: true, blockedBrowserHosts: [] },
      request: { op: "screenshot", tabRef: { threadId: "env:a", tabId: "tab-1", generation: 1 } },
    });
    await flush();
    const reply = socket.sent.find((frame) => frame["type"] === "screen_tab_reply");
    assert.deepEqual(reply?.["outcome"], { kind: "refused", reason: "redaction_refused", ...(takes ? { diagnostic } : {}) }, "takes: " + takes);
  }
});

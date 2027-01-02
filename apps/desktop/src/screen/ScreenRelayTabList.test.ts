// Reconnect ordering & metadata isolation guards for ScreenRelay tab_list synchronization.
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
  send(text: string): void { this.sent.push(JSON.parse(text) as Frame); }
  close(): void {}
  receive(frame: Frame): void { this.onmessage?.({ data: JSON.stringify(frame) }); }
}

const stateEvent = (threadId: string, tabId: string): AutomationEvent => ({
  kind: "state", ref: { threadId, tabId, generation: 1 }, surfaceGeneration: 1, controller: "agent",
  nav: { phase: "loaded", canGoBack: false, canGoForward: false },
});

function relayWith(t: TestContext, automation: ScreenRelayDeps["automation"]) {
  const sockets: FakeSocket[] = [];
  const timers: Array<() => void> = [];
  const relay = createScreenRelay({
    automation, connect: () => { const s = new FakeSocket(); sockets.push(s); return s; },
    machine: "mac", log: () => undefined, setTimer: (run) => timers.push(run), clearTimer: () => undefined,
  });
  t.after(() => relay.stop());
  relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "tok", credential: "C".repeat(43) });
  const attaching = () => {
    const s = sockets.at(-1)!;
    s.onopen?.({});
    s.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true, screenRelayCapUpdate: true });
    return s;
  };
  const accept = (s: FakeSocket) => s.receive({ type: "command_result", reqId: s.sent.at(-1)!["reqId"], ok: true });
  const reconnect = () => { sockets.at(-1)!.onclose?.({}); timers.at(-1)!(); };
  return { attaching, accept, reconnect };
}

test("reconnected desktop lists open agent tabs once per connection then advertises tabs_listed", (t) => {
  const open = [{ threadKey: "env:a", event: stateEvent("env:a", "tab-1") }, { threadKey: "env:b", event: stateEvent("env:b", "tab-2") }];
  const h = relayWith(t, { epoch: EPOCH, openAgentTabs: () => open, portFor: () => ({ subscribe: () => () => undefined, dispose: () => undefined }) as unknown as AutomationPort });
  for (const round of ["first", "reconnected"]) {
    const socket = h.attaching();
    h.accept(socket);
    const listed = socket.sent.slice(2);
    assert.deepEqual(
      listed.map((f) => (f["type"] === "screen_tab_event" ? [f["threadKey"], (f["tabRef"] as Frame)["tabId"]] : f["capabilities"])),
      [["env:a", "tab-1"], ["env:b", "tab-2"], ["blocked_browser_hosts", "browser_capture_redaction", "browser_field_writes", "browser_holds", "tab_list", "tabs_listed"]],
      round,
    );
    h.accept(socket);
    assert.equal(socket.sent.length, 5, round);
    h.reconnect();
  }
});

test("openAgentTabs exposes ownership without leaking page URL or title", async (t) => {
  const h = portsHarness();
  t.after(() => h.ports.destroy());
  const opening = h.ports.portFor(THREAD).openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Success", url: "https://example.com/private", title: "Private" } });
  await opening;
  const [listed] = h.ports.openAgentTabs();
  assert.equal(listed?.threadKey, THREAD);
  assert.notEqual(listed?.threadKey, OTHER);
  assert.ok(!JSON.stringify(listed).includes("rivate"));
  h.remove(runtime);
  await flush();
  assert.deepEqual(h.ports.openAgentTabs(), []);
});

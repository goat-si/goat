// Security, isolation & race guards for claiming person-owned browser tabs (S1-S15).
import { strict as assert } from "node:assert";
import { after, afterEach, test } from "node:test";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import { closeDisallowedAgentTabs } from "../../screen/relayBrowserPolicy.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import { cancelRelayRequest, deadlineClock, settleRelayRequest, type AgentTabRef, type AutomationPort } from "./AutomationPort.ts";
import { titleWithoutAddress } from "./AutomationPersonTabs.ts";
import { runtimeTabIdFor } from "./AutomationPortsContract.ts";
import { installAgentBrowserPolicy, resetAgentBrowserPolicyFloor } from "./browserPolicy.ts";
import { echoPage, flush, harness, id, openTab, OTHER, state, THREAD } from "./testing/automationPorts.test.harness.ts";

const PERSISTENT = "persist:goat2-browser";
const PAGE = "https://shop.example/cart?token=abc";
const runtimeOf = (tabId: string, thread = THREAD) => runtimeTabIdFor(thread, tabId) as string;
const success = (url: string, title: string) => ({ kind: "Success", url, title }) as const;

const alive = setInterval(() => {}, 1_000);
after(() => clearInterval(alive));
afterEach(() => {
  resetAgentBrowserPolicyFloor();
  installAgentBrowserPolicy({ generation: 1, agentAccess: true, blockedBrowserHosts: [] } as never);
  resetAgentBrowserPolicyFloor();
});

function person(opts: Parameters<typeof harness>[2] = {}) {
  const h = harness(1000, 5_000, { partition: PERSISTENT, ...opts });
  const port = h.ports.portFor(THREAD);
  const open = (tabId = "mine", over: Partial<DesktopPreviewTabState> = {}, thread = THREAD) => {
    const runtime = runtimeOf(tabId, thread);
    h.set(runtime, state(runtime, { webContentsId: 70, navStatus: success(PAGE, "Your cart"), ...over }));
    return runtime;
  };
  return { h, port, open };
}
const ask = (port: AutomationPort, seq: number, request: Record<string, unknown>, budget = 5_000) =>
  serveRequest(port, id(seq), request, deadlineClock() + budget, deadlineClock);
const claim = (port: AutomationPort, seq: number, tabId: string, over: Record<string, unknown> = {}) =>
  ask(port, seq, { op: "claim_external_tab", engine: "builtin", tabId, ...over });
const release = (port: AutomationPort, through: string, seq = 900) => ask(port, seq, { op: "release_claimed_tabs", through });
const reasonOf = (outcome: { readonly kind: string; readonly reason?: string }) => (outcome.kind === "refused" ? outcome.reason : outcome.kind);
const refOf = (outcome: unknown): AgentTabRef => {
  const ref = (outcome as { tabRef?: AgentTabRef }).tabRef;
  assert.ok(ref, JSON.stringify(outcome));
  return ref;
};
const popup = (openerTabId: string, n: number, over: Partial<ManagedPopupTabRecord> = {}): ManagedPopupTabRecord & { closed: boolean } => {
  const record = {
    tabId: `${openerTabId}:popup:${n}`, openerTabId, url: `https://popup.example/${n}`, openerOrigin: "https://shop.example",
    hidden: false, openedHidden: false, adopted: false, reveal: () => {}, closed: false,
    close: () => void (record.closed = true),
    webContents: { id: 500 + n, isDestroyed: () => false, getURL: () => `https://popup.example/${n}`, getTitle: () => `Popup ${n}`, isLoadingMainFrame: () => false, once: () => {}, on: () => {}, off: () => {} } as never,
    ...over,
  };
  return record;
};

test("S1-S7: unclaimed, cross-thread, incognito, policy-blocked, and non-web tabs cannot be leaked or claimed", async () => {
  assert.equal(titleWithoutAddress("shop.example/cart?token=abc", PAGE), "");
  assert.equal(titleWithoutAddress("bücher.example/reset?token=abc123", "https://xn--bcher-kva.example/reset?token=abc123"), "");

  const { port, open } = person();
  const runtime = open();
  const theirs = open("mine", {}, OTHER);
  assert.equal(reasonOf(await ask(port, 1, { op: "select_tab", tabId: runtime })), "unclaimed_tab");
  assert.equal(reasonOf(await ask(port, 2, { op: "observe", tabRef: { threadId: THREAD, tabId: runtime, generation: 1 } })), "tab_closed");
  assert.equal(reasonOf(await claim(port, 3, theirs)), "not_owner");

  for (const partition of ["goat2-browser-ephemeral-0123", null]) {
    const inc = person({ partition });
    const rt = inc.open();
    assert.deepEqual((await ask(inc.port, 1, { op: "list_tabs" }) as { value: unknown }).value, { tabs: [] });
    assert.equal(reasonOf(await claim(inc.port, 2, rt, { mentionId: "tab_1" })), "restricted_url");
  }

  installAgentBrowserPolicy({ generation: 2, agentAccess: true, blockedBrowserHosts: ["shop.example"] } as never);
  const pol = person();
  const blocked = pol.open();
  const file = pol.open("file", { navStatus: success("file:///etc/passwd", "passwd") });
  assert.equal(reasonOf(await claim(pol.port, 1, blocked, { mentionId: "tab_1" })), "params_not_allowed");
  assert.equal(reasonOf(await claim(pol.port, 2, file, { mentionId: "tab_1" })), "restricted_url");
});

test("S8: re-checks human control, close, cancel, and navigation that happen while claim waits", async () => {
  const gate: { open?: () => void } = {};
  const lookup = () => new Promise((resolve) => (gate.open = () => resolve([{ address: "93.184.216.34", family: 4 }])));
  const cases: Array<[string, (h: ReturnType<typeof harness>, runtime: string) => void, string]> = [
    ["human control", (h, rt) => h.set(rt, state(rt, { webContentsId: 70, navStatus: success(PAGE, "x"), controller: "human" })), "user_in_control"],
    ["closed", (h, rt) => h.remove(rt), "tab_closed"],
    ["cancelled", () => cancelRelayRequest(id(1)), "expired"],
    ["navigated", (h, rt) => h.set(rt, state(rt, { webContentsId: 70, navStatus: success("https://bank.example/", "x") })), "unavailable"],
  ];
  for (const [name, change, reason] of cases) {
    const { h, port, open } = person({ egress: { dnsCheck: true, lookup: lookup as never } });
    const rt = open();
    const claiming = claim(port, 1, rt);
    while (gate.open === undefined) await flush();
    change(h, rt);
    gate.open();
    delete gate.open;
    assert.equal(reasonOf(await claiming), reason, name);
    assert.equal(h.ports.isAgentTab(rt), false, name);
    settleRelayRequest(id(1));
  }
});

test("claiming an agent tab respects local and remote control and reclaims only after release", async (t) => {
  const { h, port, open } = person();
  t.after(() => h.ports.destroy());
  const { ref, runtime } = await openTab(h, port);
  const navigate = (seq: number) => ask(port, seq, { op: "navigate", tabRef: ref, url: "https://example.com/next" });
  const page = h.tabs.get(runtime)!;
  h.set(runtime, { ...page, controller: "human" });
  assert.equal(reasonOf(await claim(port, 2, runtime)), "user_in_control");
  h.set(runtime, { ...page, controller: "none" });
  assert.equal(reasonOf(await ask(port, 3, { op: "status", tabRef: ref })), "not_in_control");
  assert.equal(reasonOf(await claim(port, 4, runtime, { expectedOrigin: "https://other.example/" })), "stale_tab_mention");
  assert.equal(reasonOf(await ask(port, 5, { op: "status", tabRef: ref })), "not_in_control");
  assert.deepEqual(refOf(await claim(port, 6, runtime)), ref);
  assert.equal((await ask(port, 7, { op: "status", tabRef: ref })).kind, "ok");
  assert.equal(reasonOf(await navigate(8)), "stale_generation");
  h.setSources(echoPage("example"));
  assert.equal((await ask(port, 9, { op: "observe", tabRef: ref })).kind, "ok");
  const taken = await port.humanTakeControl?.(ref);
  assert.ok(taken && !("kind" in taken));
  assert.equal(reasonOf(await claim(port, 10, runtime)), "user_in_control");

  assert.equal((await ask(port, 11, { op: "human_release_control", tabRef: ref })).kind, "ok");
  assert.deepEqual(refOf(await claim(port, 12, runtime)), ref);
  assert.equal(reasonOf(await navigate(13)), "stale_generation");
  await ask(port, 14, { op: "click", tabRef: ref, target: { kind: "selector", selector: "role=heading" } });
  assert.equal(reasonOf(await navigate(15)), "stale_generation");
  assert.equal((await ask(port, 16, { op: "observe", tabRef: ref, internal: true })).kind, "ok");
  assert.equal(reasonOf(await navigate(17)), "stale_generation");
  assert.equal((await ask(port, 18, { op: "observe", tabRef: ref })).kind, "ok");
  assert.equal((await navigate(19)).kind, "ok");

  const mentioned = open("mine", { controller: "human" });
  assert.equal(reasonOf(await claim(port, 20, mentioned, { mentionId: "tab_1" })), "user_in_control");
  assert.equal(h.ports.isAgentTab(mentioned), false);

  const waking = open("waking");
  port.subscribe((event) => {
    if (event.kind === "state" && event.ref.tabId === waking && event.reset === "opened") {
      h.set(waking, { ...h.tabs.get(waking)!, controller: "human" });
    }
  });
  assert.equal(reasonOf(await claim(port, 21, waking)), "user_in_control");
  assert.equal(h.ports.isAgentTab(waking), false);
});

test("S9-S12: agent never closes person tab, secret fence survives release, pre-claim popups stay private, held inputs release", async () => {
  const popups: Array<ManagedPopupTabRecord & { closed: boolean }> = [];
  const { h, port, open } = person({ fillSecretField: async () => "ok", popups: () => popups.filter((e) => !e.closed) });
  const runtime = open();
  const before = popup(runtime, 1);
  popups.push(before);
  const ref = refOf(await claim(port, 1, runtime));

  assert.equal(reasonOf(await ask(port, 2, { op: "close", tabRef: ref })), "user_owned_tab");
  const hidden = popup(runtime, 2, { hidden: true, openedHidden: true, sourceWebContentsId: 70 });
  const shown = popup(runtime, 3, { sourceWebContentsId: 70 });
  popups.push(hidden, shown);
  for (const each of popups) h.set(each.tabId, state(each.tabId, { webContentsId: each.webContents.id, navStatus: success(each.url, "") }));
  assert.equal(h.ports.isPrivatePopup(before.tabId), true);
  assert.equal(reasonOf(await ask(port, 3, { op: "select_tab", tabId: before.tabId })), "tab_closed");

  assert.equal((await port.fillSecret(id(4), ref, { origin: "https://shop.example", backendNodeId: 5 }, "hunter2-long-secret")).kind, "dispatched");
  const lease = await port.cdp(ref);
  assert.ok("send" in lease);
  await lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 5, y: 5, button: "left", clickCount: 1 }, id(5));
  let isOn = (_answer: object): void => {};
  h.setOnSend((method) => (method === "Runtime.enable" ? new Promise((resolve) => { isOn = resolve; }) : undefined));
  const reader = port.logs(ref, 0);
  await flush();
  const beforeRelease = h.sent.length;
  await release(port, id(5));
  await flush();
  await flush();

  assert.equal(h.ports.isAgentTab(runtime), false);
  assert.equal(h.ports.posterSecretGuard(runtime).fenced, true);
  assert.ok(h.sent.slice(beforeRelease).some(([, , params]) => params["type"] === "mouseReleased"));
  // Its console goes off for good, also when a reader still waits for it.
  isOn({});
  await reader;
  assert.deepEqual(h.sent.slice(beforeRelease).map(([, method]) => method).filter((method) => /^Runtime\.(?:en|dis)able$/u.test(method)), ["Runtime.disable"]);
  assert.deepEqual(popups.map((e) => e.closed), [false, true, false]);
  assert.equal(await closeDisallowedAgentTabs([port], { generation: 2, agentAccess: true, blockedBrowserHosts: ["shop.example"] } as never), 0);
});

test("S15: evaluate and emulate racing a release never execute after the tab is given back", async () => {
  const kit = person({ evaluateExpression: async () => { kit.h.calls.push("evaluated"); return { value: 1 }; } });
  const tab = kit.open();
  kit.h.setSources(echoPage("not-a-secret"));
  const held = refOf(await claim(kit.port, 1, tab));
  kit.h.setDocRead(() => { kit.port.releaseClaimedTabs?.(id(1)); });
  await kit.port.evaluate(id(2), held, "1");
  const evalIdx = kit.h.calls.indexOf("evaluated");
  assert.ok(evalIdx === -1 || evalIdx < kit.h.calls.findIndex((c) => c.startsWith("dialogs")));

  const em = person();
  const rt = em.open();
  const ref = refOf(await claim(em.port, 1, rt));
  const emulating = ask(em.port, 2, { op: "emulate", tabRef: ref, emulation: { viewport: { width: 400, height: 700 } } });
  em.port.releaseClaimedTabs?.(id(2));
  assert.equal(reasonOf(await emulating), "tab_closed");
  assert.ok(!em.h.sent.some(([, m]) => m === "Emulation.setDeviceMetricsOverride"));
});

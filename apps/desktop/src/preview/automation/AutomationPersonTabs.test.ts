// The person's own Browser tabs as the agent of their thread may see, claim and lose them (AutomationPersonTabs.ts;
// invariants S1 to S12 of docs/design/devlog/2026-12-23-browser-builtin-core-parity.md).
import { strict as assert } from "node:assert";
import { after, afterEach, test } from "node:test";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import { closeDisallowedAgentTabs } from "../../screen/relayBrowserPolicy.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import { cancelRelayRequest, deadlineClock, settleRelayRequest, type AgentTabRef, type AutomationEvent, type AutomationPort } from "./AutomationPort.ts";
import { titleWithoutAddress } from "./AutomationPersonTabs.ts";
import { runtimeTabIdFor } from "./AutomationPortsContract.ts";
import { installAgentBrowserPolicy, resetAgentBrowserPolicyFloor } from "./browserPolicy.ts";
import { E, echoPage, flush, harness, id, OTHER, state, THREAD } from "./testing/automationPorts.test.harness.ts";

const PERSISTENT = "persist:goat2-browser";
const PAGE = "https://shop.example/cart?token=abc";
const runtimeOf = (tabId: string, thread = THREAD) => runtimeTabIdFor(thread, tabId) as string;
const success = (url: string, title: string) => ({ kind: "Success", url, title }) as const;

// The waits of a claim and a release never keep the app alive on their own, so the test has to.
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
  /** The person opens a tab in a thread; nothing of the agent is involved. */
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

test("S1, S2: an unclaimed tab lists its id, site and title only, and a title that is really the address is dropped", async () => {
  const { h, port, open } = person();
  const runtime = open();
  const listed = await ask(port, 1, { op: "list_tabs" });
  assert.deepEqual((listed as { value: unknown }).value, { tabs: [{ tabId: runtime, owner: "unclaimed", origin: "https://shop.example", title: "Your cart" }] });
  assert.equal(h.ports.isAgentTab(runtime), false, "listing a tab changes nothing about it");
  assert.equal(h.sent.length, 0, "and sends its page nothing");
  for (const title of ["shop.example/cart?token=abc", "https://shop.example/cart?token=abc", "www.shop.example", "SHOP.example/"]) {
    assert.equal(titleWithoutAddress(title, PAGE), "", title);
  }
  assert.equal(titleWithoutAddress("report%20q3.pdf", "https://shop.example/f/report%20q3.pdf?sig=1"), "");
  assert.equal(titleWithoutAddress("Shop.example deals", PAGE), "Shop.example deals");
  assert.equal(titleWithoutAddress("bücher.example/reset?token=abc123", "https://xn--bcher-kva.example/reset?token=abc123"), "");
});

test("an unclaimed tab gives a caller nothing: no selection by id or address, no reference, no event", async () => {
  const { port, open } = person();
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const runtime = open();
  assert.equal(reasonOf(await ask(port, 1, { op: "select_tab", tabId: runtime })), "unclaimed_tab");
  assert.equal(reasonOf(await ask(port, 2, { op: "select_tab", url: PAGE })), "tab_closed");
  const guessed = { threadId: THREAD, tabId: runtime, generation: 1 };
  for (const [seq, request] of [{ op: "observe" }, { op: "status" }, { op: "screenshot" }, { op: "navigate", url: "https://a.example/" }, { op: "close" }].entries()) {
    assert.equal(reasonOf(await ask(port, 10 + seq, { ...request, tabRef: guessed })), "tab_closed", request.op);
  }
  assert.equal(port.readTabFavicon?.(guessed), null);
  await flush();
  assert.deepEqual(events, []);
});

test("S4: another thread's tab is neither listed nor claimed, and its id alone decides", async () => {
  const { port, open } = person();
  const theirs = open("mine", {}, OTHER);
  assert.deepEqual((await ask(port, 1, { op: "list_tabs" }) as { value: unknown }).value, { tabs: [] });
  assert.equal(reasonOf(await claim(port, 2, theirs)), "not_owner");
  assert.equal(reasonOf(await claim(port, 3, runtimeOf("never-existed", OTHER))), "not_owner");
});

test("S5: a tab in an incognito partition, or one this build cannot name, is neither listed nor claimed, mentioned or not", async () => {
  for (const partition of ["goat2-browser-ephemeral-0123", null]) {
    const { port, open, h } = person({ partition });
    const runtime = open();
    assert.deepEqual((await ask(port, 1, { op: "list_tabs" }) as { value: unknown }).value, { tabs: [] });
    assert.equal(reasonOf(await claim(port, 2, runtime)), "restricted_url");
    assert.equal(reasonOf(await claim(port, 3, runtime, { mentionId: "tab_1" })), "restricted_url");
    assert.equal(reasonOf(await ask(port, 4, { op: "select_tab", tabId: runtime })), "tab_closed");
    assert.equal(h.ports.isAgentTab(runtime), false);
  }
});

test("S7: a page the agent policy forbids, or one that is no web page, is neither listed nor claimed", async () => {
  const { port, open } = person();
  installAgentBrowserPolicy({ generation: 2, agentAccess: true, blockedBrowserHosts: ["shop.example"] } as never);
  const blocked = open();
  const file = open("file", { navStatus: success("file:///etc/passwd", "passwd") });
  assert.deepEqual((await ask(port, 1, { op: "list_tabs" }) as { value: unknown }).value, { tabs: [] });
  assert.equal(reasonOf(await claim(port, 2, blocked, { mentionId: "tab_1" })), "params_not_allowed");
  assert.equal(reasonOf(await claim(port, 3, file, { mentionId: "tab_1" })), "restricted_url");
});

test("a claimed tab works like an agent tab, and a mentioned one is claimed by its short id", async () => {
  const { h, port, open } = person();
  const runtime = open();
  const claimed = await claim(port, 1, "mine", { mentionId: "tab_1" });
  const ref = refOf(claimed);
  assert.equal(ref.tabId, runtime);
  assert.equal(h.ports.isAgentTab(runtime), true);
  assert.ok(h.calls.includes(`wakeGuest ${runtime}`), "a throttled page runs again");
  assert.equal((await port.navigate(id(2), ref, "https://shop.example/pay")).kind, "dispatched");
  const listed = (await ask(port, 3, { op: "list_tabs" }) as { value: { tabs: Array<Record<string, unknown>> } }).value.tabs;
  assert.deepEqual(listed.map((tab) => [tab["tabId"], tab["openedBy"], tab["owner"]]), [[runtime, "person", undefined]]);
  // A second mention, and a plain select, answer the same reference.
  assert.deepEqual(refOf(await claim(port, 4, runtime, { mentionId: "tab_1" })), ref);
  assert.deepEqual(refOf(await ask(port, 5, { op: "select_tab", tabId: runtime })), ref);
});

test("S6: claimTab waits for a person who is using the tab; their mention binds it and every step still waits", async () => {
  const { h, port, open } = person();
  const runtime = open("mine", { controller: "human" });
  assert.equal(reasonOf(await claim(port, 1, runtime)), "user_in_control");
  // The refusal comes before the address is compared, so it cannot confirm a guess.
  assert.equal(reasonOf(await claim(port, 2, runtime, { expectedUrl: "https://guess.example/" })), "user_in_control");
  const ref = refOf(await claim(port, 3, runtime, { mentionId: "tab_1" }));
  assert.equal(reasonOf(await port.navigate(id(4), ref, "https://shop.example/x")), "user_in_control");
  h.set(runtime, state(runtime, { webContentsId: 70, navStatus: success(PAGE, "Your cart"), controller: "none" }));
  assert.equal((await port.navigate(id(5), ref, "https://shop.example/x")).kind, "dispatched");
});

test("a claim that expects another page is refused", async () => {
  const { port, open } = person();
  const runtime = open();
  assert.equal(reasonOf(await claim(port, 1, runtime, { expectedOrigin: "https://bank.example" })), "stale_tab_mention");
  assert.equal(reasonOf(await claim(port, 2, runtime, { expectedUrl: "https://shop.example/other" })), "stale_tab_mention");
  refOf(await claim(port, 3, runtime, { expectedOrigin: "https://shop.example", expectedUrl: PAGE }));
});

test("S8: what changed while the claim waited is checked again before the record is written", async () => {
  const gate: { open?: () => void } = {};
  const lookup = () => new Promise((resolve) => (gate.open = () => resolve([{ address: "93.184.216.34", family: 4 }])));
  const cases: Array<[string, (h: ReturnType<typeof harness>, runtime: string) => void, string]> = [
    ["the person starts using it", (h, runtime) => h.set(runtime, state(runtime, { webContentsId: 70, navStatus: success(PAGE, "x"), controller: "human" })), "user_in_control"],
    ["the person closes it", (h, runtime) => h.remove(runtime), "tab_closed"],
    ["the cell stops", () => cancelRelayRequest(id(1)), "expired"],
    ["another site loads", (h, runtime) => h.set(runtime, state(runtime, { webContentsId: 70, navStatus: success("https://bank.example/", "x") })), "unavailable"],
  ];
  for (const [name, change, reason] of cases) {
    const { h, port, open } = person({ egress: { dnsCheck: true, lookup: lookup as never } });
    const runtime = open();
    const claiming = claim(port, 1, runtime);
    while (gate.open === undefined) await flush();
    change(h, runtime);
    gate.open();
    delete gate.open;
    assert.equal(reasonOf(await claiming), reason, name);
    assert.equal(h.ports.isAgentTab(runtime), false, name);
    settleRelayRequest(id(1));
  }
});

test("S9, S10: the end of the run gives the tab back open, with the person's rules at once and old references stale", async () => {
  const { h, port, open } = person();
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const runtime = open("mine", { zoomFactor: 1.5 });
  const ref = refOf(await claim(port, 3, runtime));
  const lease = await port.cdp(ref);
  assert.ok("send" in lease);
  assert.equal(h.ports.authorizedLoopbackOrigin(runtime), null);
  assert.equal((await release(port, id(3))).kind, "ok");
  assert.equal(h.ports.isAgentTab(runtime), false, "network, dialog and permission rules ask this");
  assert.equal(h.ports.agentThreadKey(runtime), null, "downloads ask this");
  assert.equal(h.ports.isClaimedPersonTab(runtime), false);
  assert.ok(h.calls.includes(`dialogs ${runtime}`), "a dialog the page waits on goes to the person");
  await flush();
  await flush();
  assert.ok(h.calls.includes(`restore ${runtime}`), "zoom and the hidden state are the person's again");
  assert.ok(h.tabs.has(runtime) && !h.calls.some((call) => call.startsWith("close")), "the tab stays open");
  assert.equal(reasonOf(await lease.send("Page.getLayoutMetrics", {}) as never), "tab_closed");
  assert.equal(reasonOf(await port.navigate(id(4), ref, "https://a.example/")), "tab_closed");
  assert.ok(events.some((event) => event.kind === "state" && event.reset === "closed" && event.ref.tabId === runtime), "the host hears that the agent lost it");
  assert.deepEqual((await ask(port, 5, { op: "list_tabs" }) as { value: { tabs: Array<{ owner?: string }> } }).value.tabs.map((tab) => tab.owner), ["unclaimed"]);
  const again = refOf(await claim(port, 6, runtime));
  assert.ok(again.generation > ref.generation);
  assert.equal(reasonOf(await port.navigate(id(7), ref, "https://a.example/")), "stale_generation");
});

test("a release ends only claims up to its request and of its own connection, and a claim it already covers is refused", async () => {
  const { h, port, open } = person();
  const runtime = open();
  refOf(await claim(port, 3, runtime));
  // The next run claims the tab again before the first run's release arrives.
  refOf(await claim(port, 8, runtime));
  await release(port, id(5));
  assert.equal(h.ports.isAgentTab(runtime), true, "the newer claim holds");
  await release(port, `${E}.host-2:99`);
  assert.equal(h.ports.isAgentTab(runtime), true, "another connection's release does not reach it");
  await release(port, id(8));
  assert.equal(h.ports.isAgentTab(runtime), false);
  await flush();
  await release(port, id(8));
  assert.equal(reasonOf(await claim(port, 7, runtime)), "expired");
  refOf(await claim(port, 9, runtime));
  assert.equal(reasonOf(await release(port, "not-an-id")), "params_not_allowed");
});

test("a claim still waiting when its run ends never lands", async () => {
  const gate: { open?: () => void } = {};
  const lookup = () => new Promise((resolve) => (gate.open = () => resolve([{ address: "93.184.216.34", family: 4 }])));
  const { h, port, open } = person({ egress: { dnsCheck: true, lookup: lookup as never } });
  const runtime = open();
  const claiming = claim(port, 4, runtime);
  while (gate.open === undefined) await flush();
  await release(port, id(4));
  gate.open();
  assert.equal(reasonOf(await claiming), "expired");
  assert.equal(h.ports.isAgentTab(runtime), false);
});

test("S9: no agent close, policy change or lost connection closes a tab the person opened; the person can", async () => {
  const closed = (h: ReturnType<typeof harness>) => h.calls.filter((call) => call.startsWith("close"));
  const first = person();
  const runtime = first.open();
  const ref = refOf(await claim(first.port, 1, runtime));
  assert.equal(reasonOf(await ask(first.port, 2, { op: "close", tabRef: ref })), "user_owned_tab");
  assert.equal(first.h.ports.isAgentTab(runtime), true);
  const policy = { generation: 2, agentAccess: true, blockedBrowserHosts: ["shop.example"] } as never;
  assert.equal(await closeDisallowedAgentTabs([first.port], policy), 0);
  assert.equal(first.h.ports.isAgentTab(runtime), false, "the agent loses the page the policy forbids");
  assert.deepEqual(closed(first.h), []);

  const second = person();
  const other = second.open();
  refOf(await claim(second.port, 1, other));
  second.port.dispose();
  assert.equal(second.h.ports.isAgentTab(other), false);
  assert.deepEqual(closed(second.h), []);

  const third = person();
  const mine = third.open();
  const held = refOf(await claim(third.port, 1, mine));
  assert.equal((await ask(third.port, 2, { op: "close", tabRef: held, byPerson: true })).kind, "ok");
  assert.deepEqual(closed(third.h), ["close mine"]);
});

test("S10: emulation is cleared before the page counts as given back, and a new claim waits for that", async () => {
  const { h, port, open } = person();
  const runtime = open();
  const ref = refOf(await claim(port, 1, runtime));
  assert.equal((await ask(port, 2, { op: "emulate", tabRef: ref, emulation: { viewport: { width: 400, height: 700 } } })).kind, "ok");
  const clear: { go?: () => void } = {};
  h.setOnSend((method) => (method === "Emulation.clearDeviceMetricsOverride" ? new Promise((resolve) => (clear.go = () => resolve({}))) : undefined));
  await release(port, id(2));
  assert.equal(h.ports.isAgentTab(runtime), false);
  while (clear.go === undefined) await flush();
  assert.ok(!h.calls.includes(`restore ${runtime}`));
  const claiming = claim(port, 5, runtime);
  await flush();
  assert.equal(h.ports.isAgentTab(runtime), false);
  clear.go();
  refOf(await claiming);
  assert.ok(h.calls.includes(`restore ${runtime}`));
});

test("a page call that outlives the claim finds out before it acts", async () => {
  const { h, port, open } = person();
  const runtime = open();
  const ref = refOf(await claim(port, 1, runtime));
  const holder = h.ports.holder(runtime);
  assert.equal(holder(), true);
  await release(port, id(1));
  assert.equal(holder(), false);
  assert.equal(h.ports.holder(runtime)(), false, "nor does a helper that starts only now");
  await flush();
  await flush();
  refOf(await claim(port, 2, runtime));
  assert.equal(holder(), false, "a later claim is not the earlier call's hold");
  assert.equal(ref.tabId, runtime);
});

test("S11: the fence after a secret fill survives the release and holds for the next claim", async () => {
  const { h, port, open } = person({ fillSecretField: async () => "ok" });
  const runtime = open();
  const ref = refOf(await claim(port, 1, runtime));
  const filled = await port.fillSecret(id(2), ref, { origin: "https://shop.example", backendNodeId: 5 }, "hunter2-long-secret");
  assert.equal(filled.kind, "dispatched", JSON.stringify(filled));
  await release(port, id(2));
  assert.equal(h.ports.posterSecretGuard(runtime).fenced, true);
  h.remove(runtime);
  assert.equal(h.ports.posterSecretGuard(runtime).fenced, false, "it ends with the tab");
});

test("S12: popups from before the claim stay private; later hidden ones close with the release and visible ones stay", async () => {
  const popups: Array<ManagedPopupTabRecord & { closed: boolean }> = [];
  const { h, port, open } = person({ popups: () => popups.filter((each) => !each.closed) });
  const runtime = open();
  const before = popup(runtime, 1);
  popups.push(before);
  refOf(await claim(port, 1, runtime));
  const nested = popup(runtime, 2, { sourceWebContentsId: before.webContents.id });
  const hidden = popup(runtime, 3, { hidden: true, openedHidden: true, sourceWebContentsId: 70 });
  const shown = popup(runtime, 4, { sourceWebContentsId: 70 });
  popups.push(nested, hidden, shown);
  for (const each of popups) h.set(each.tabId, state(each.tabId, { webContentsId: each.webContents.id, navStatus: success(each.url, "") }));
  const listed = (await ask(port, 2, { op: "list_tabs" }) as { value: { tabs: Array<{ tabId: string }> } }).value.tabs.map((tab) => tab.tabId);
  assert.deepEqual(listed, [runtime, hidden.tabId, shown.tabId]);
  assert.equal(h.ports.isPrivatePopup(before.tabId), true);
  assert.equal(h.ports.isPrivatePopup(nested.tabId), true);
  assert.equal(reasonOf(await ask(port, 3, { op: "select_tab", tabId: before.tabId })), "tab_closed");
  const mine = refOf(await ask(port, 4, { op: "select_tab", tabId: hidden.tabId }));
  const theirs = refOf(await ask(port, 5, { op: "select_tab", tabId: shown.tabId }));
  assert.ok(mine.generation > 1_000_000, "an id an earlier claim used is not taken for stale");
  assert.equal(reasonOf(await ask(port, 6, { op: "close", tabRef: theirs })), "user_owned_tab");
  await release(port, id(6));
  assert.equal(h.ports.isAgentTab(hidden.tabId), false);
  assert.equal(h.ports.isAgentTab(shown.tabId), false);
  assert.deepEqual(popups.map((each) => each.closed), [false, false, true, false]);
});

test("a mention wakes a hibernated tab, and a tab that never comes back is closed for the agent", async () => {
  const { h, port } = person();
  const runtime = runtimeOf("mine");
  const claiming = claim(port, 1, "mine", { mentionId: "tab_1" });
  while (h.wakes.length === 0) await flush();
  assert.deepEqual(h.wakes, [{ threadKey: THREAD, tabId: "mine" }]);
  h.set(runtime, state(runtime, { webContentsId: 71, navStatus: success(PAGE, "Your cart") }));
  assert.equal(refOf(await claiming).tabId, runtime);
  const gone = await serveRequest(port, id(2), { op: "claim_external_tab", engine: "builtin", tabId: "gone", mentionId: "tab_2" }, deadlineClock() + 150, deadlineClock);
  assert.ok(["expired", "tab_closed"].includes(String(reasonOf(gone))));
});

test("only the builtin engine is claimed here, and a malformed claim is refused", async () => {
  const { port, open } = person();
  const runtime = open();
  assert.equal(reasonOf(await ask(port, 1, { op: "claim_external_tab", engine: "chrome", tabId: runtime })), "unsupported_op");
  assert.equal(reasonOf(await ask(port, 2, { op: "claim_external_tab", engine: "builtin", tabId: 5 })), "params_not_allowed");
  assert.equal(reasonOf(await ask(port, 3, { op: "claim_external_tab", engine: "builtin", tabId: runtime, mentionId: true })), "params_not_allowed");
});

test("S10: a button and a key the agent holds down are let go on the page when it goes back", async () => {
  const { h, port, open } = person();
  const runtime = open();
  const ref = refOf(await claim(port, 1, runtime));
  const lease = await port.cdp(ref);
  assert.ok("send" in lease);
  await lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 5, y: 5, button: "left", clickCount: 1 }, id(2));
  await lease.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Shift", code: "ShiftLeft", windowsVirtualKeyCode: 16 }, id(3));
  const before = h.sent.length;
  await release(port, id(3));
  await flush();
  await flush();
  const types = h.sent.slice(before).map(([, , params]) => params["type"]);
  assert.ok(types.includes("mouseReleased") && types.includes("keyUp"), JSON.stringify(types));
});

test("S15: script the agent asked for does not run once the tab went back while its documents were read", async () => {
  const { h, port, open } = person({ evaluateExpression: async () => { h.calls.push("evaluated"); return { value: 1 }; } });
  const runtime = open();
  h.setSources(echoPage("not-a-secret"));
  const ref = refOf(await claim(port, 1, runtime));
  assert.equal((await port.evaluate(id(2), ref, "1")).receipt.kind, "dispatched");
  assert.ok(h.calls.includes("evaluated"));
  h.calls.length = 0;
  // The last document read of the call is where the release lands.
  let reads = 0;
  h.setDocRead(() => { reads += 1; });
  await port.evaluate(id(3), ref, "1");
  const last = reads;
  h.calls.length = 0;
  for (let at = 1; at <= last; at += 1) {
    const kit = person({ evaluateExpression: async () => { kit.h.calls.push("evaluated"); return { value: 1 }; } });
    const tab = kit.open();
    kit.h.setSources(echoPage("not-a-secret"));
    const held = refOf(await claim(kit.port, 1, tab));
    let seen = 0;
    kit.h.setDocRead(() => { seen += 1; if (seen === at) kit.port.releaseClaimedTabs?.(id(1)); });
    const ran = await kit.port.evaluate(id(2), held, "1");
    const evaluatedAfterRelease = kit.h.calls.indexOf("evaluated") > kit.h.calls.findIndex((call) => call.startsWith("dialogs"));
    assert.ok(!kit.h.calls.includes("evaluated") || !evaluatedAfterRelease, `release at read ${at}: ${JSON.stringify(ran.receipt)}`);
  }
});

test("S10: what the agent set on a popup the person keeps is cleared too", async () => {
  const popups: Array<ManagedPopupTabRecord & { closed: boolean }> = [];
  const { h, port, open } = person({ popups: () => popups.filter((each) => !each.closed) });
  const runtime = open();
  refOf(await claim(port, 1, runtime));
  const shown = popup(runtime, 1, { sourceWebContentsId: 70 });
  popups.push(shown);
  h.set(shown.tabId, state(shown.tabId, { webContentsId: shown.webContents.id, navStatus: success(shown.url, "") }));
  const ref = refOf(await ask(port, 2, { op: "select_tab", tabId: shown.tabId }));
  assert.equal((await ask(port, 3, { op: "emulate", tabRef: ref, emulation: { viewport: { width: 400, height: 700 } } })).kind, "ok");
  assert.equal((await ask(port, 4, { op: "route", tabRef: ref, route: { pattern: "*/api/*", action: { kind: "abort", errorReason: "failed" } } })).kind, "ok");
  const before = h.sent.length;
  await release(port, id(4));
  const cleared = () => h.sent.slice(before).filter(([tab]) => tab === shown.tabId).map(([, method]) => method);
  for (let i = 0; i < 1_000 && !h.calls.includes(`restore ${shown.tabId}`); i += 1) await flush();
  assert.ok(cleared().includes("Emulation.clearDeviceMetricsOverride") && cleared().includes("Fetch.disable"), JSON.stringify(cleared()));
  assert.equal(shown.closed, false);
});

test("a policy that forbids a visible popup takes it from the agent and leaves it open", async () => {
  const popups: Array<ManagedPopupTabRecord & { closed: boolean }> = [];
  const { h, port, open } = person({ popups: () => popups.filter((each) => !each.closed) });
  const runtime = open();
  refOf(await claim(port, 1, runtime));
  for (const n of [1, 2]) {
    const each = popup(runtime, n, { sourceWebContentsId: 70 });
    popups.push(each);
    h.set(each.tabId, state(each.tabId, { webContentsId: each.webContents.id, navStatus: success(each.url, "") }));
  }
  const [adopted, other] = popups;
  assert.ok(adopted && other);
  const ref = refOf(await ask(port, 2, { op: "select_tab", tabId: adopted.tabId }));
  await closeDisallowedAgentTabs([port], { generation: 2, agentAccess: true, blockedBrowserHosts: ["popup.example"] } as never);
  assert.equal(reasonOf(await ask(port, 3, { op: "status", tabRef: ref })), "tab_closed");
  assert.deepEqual(popups.map((each) => each.closed), [false, false]);
  const listed = (await ask(port, 4, { op: "list_tabs" }) as { value: { tabs: Array<{ tabId: string }> } }).value.tabs.map((tab) => tab.tabId);
  assert.deepEqual(listed, [runtime], "the agent keeps the tab whose page is allowed and cannot find the popups again");
});

test("a late release of an earlier connection does not reopen the door for a claim that is over", async () => {
  const { port, open } = person();
  const runtime = open();
  await release(port, id(9));
  await release(port, `${E}.host-0:4`);
  assert.equal(reasonOf(await claim(port, 8, runtime)), "expired");
});

test("S15: an emulation whose session came only after the release leaves the page alone", async () => {
  const { h, port, open } = person();
  const runtime = open();
  const ref = refOf(await claim(port, 1, runtime));
  const emulating = ask(port, 2, { op: "emulate", tabRef: ref, emulation: { viewport: { width: 400, height: 700 } } });
  port.releaseClaimedTabs?.(id(2));
  assert.equal(reasonOf(await emulating), "tab_closed");
  assert.ok(!h.sent.some(([, method]) => method === "Emulation.setDeviceMetricsOverride"));
});

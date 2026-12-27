// A person's keyboard never reaches a tab an agent holds until the person clicks into the page or takes the tab over, and
// only that deliberate act ends the agent's lease with user_in_control.
import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { createAgentKeyboardShield } from "./AgentKeyboardShield.ts";
import { createPreviewManager } from "./Manager.ts";
import { HUMAN_INPUT_CHANNEL } from "./GuestProtocol.ts";
import { AGENT_INPUT_ECHO_TTL_MS, agentInputOptionsForCdp, createGuestInput, HUMAN_INPUT_IDLE_MS, HUMAN_TYPING_IDLE_MS } from "./Input.ts";
import { createTabStore } from "./TabLife.ts";
import type { AgentTabRef, CdpLease } from "./automation/AutomationPort.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import { flush, makeListenedWebContents, makeTestHostWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";

const KEY = { type: "keyDown", key: "a", code: "KeyA", meta: false, control: false, shift: false, alt: false, isAutoRepeat: false, isComposing: false };

function makeGuest(id: number) {
  const guest = makeListenedWebContents(id);
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  const hooks: { onSend?: (method: string, params: Record<string, unknown>) => void } = {};
  let attached = false;
  const host = makeTestHostWebContents();
  Object.assign(guest.webContents, {
    hostWebContents: host,
    isFocused: () => false,
    insertText: async (text: string) => { sent.push({ method: "insertText", params: { text } }); },
    sendInputEvent: (event: Record<string, unknown>) => { sent.push({ method: "sendInputEvent", params: event }); },
    debugger: {
      isAttached: () => attached,
      attach: () => { attached = true; },
      detach: () => { attached = false; },
      on: () => undefined,
      off: () => undefined,
      sendCommand: async (method: string, params: Record<string, unknown> = {}) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        if (method.startsWith("Input.")) { sent.push({ method, params }); hooks.onSend?.(method, params); }
        return {};
      },
    },
  });
  return {
    guest, host, sent, hooks,
    /** An OS key on its way to the page; true when the page gets it. */
    osKey: (over: Partial<typeof KEY> = {}): boolean => {
      const preventDefault = mock.fn();
      guest.listeners.get("before-input-event")!({ preventDefault } as never, { ...KEY, ...over } as never);
      return preventDefault.mock.callCount() === 0;
    },
    mouseDown: (over: Record<string, unknown> = {}): void => {
      guest.listeners.get("before-mouse-event")!({ preventDefault: () => undefined } as never, { type: "mouseDown", button: "left", x: 40, y: 40, ...over } as never);
    },
    report: (raw: Record<string, unknown>): void => { guest.ipcListeners.get(HUMAN_INPUT_CHANNEL)!({} as never, raw as never); },
  };
}

async function openAgentTab() {
  const kit = makeTestPort("darwin");
  const manager = createPreviewManager(kit.port, {
    egress: { dnsCheck: false },
    browserPartitions: { partitionOf: () => "persist:goat2-browser", has: () => true },
  });
  const first = makeGuest(501);
  const guests = new Map([[501, first]]);
  kit.setFromId((id) => guests.get(id)?.guest.webContents ?? null);
  let tabId = "";
  manager.subscribeAgentTabRequests((req) => {
    if (req.action !== "open") return;
    tabId = runtimeTabIdFor(req.threadKey, req.tabId)!;
    void manager.createTab(tabId).then(() => manager.registerWebview(tabId, 501));
  });
  // What the renderer was last told, as the IPC forwarder (a subscriber added after the manager exists) sees it.
  const seen = { shielded: false, controller: "none", count: 0 };
  manager.subscribeStateChanges((id, state) => {
    if (id !== tabId) return;
    seen.shielded = state.keyboardShielded === true;
    seen.controller = state.controller as string;
    seen.count += 1;
  });
  let seq = 0;
  const id = () => `${manager.automation.epoch}.host0123456789abcdef-1:${++seq}`;
  const port = manager.automation.portFor("env-1:thr-shield");
  const ref = (await port.openAgentTab({ requestId: id(), url: "https://example.com/" })) as AgentTabRef;
  assert.equal("kind" in ref, false, JSON.stringify(ref));
  const lease = async (): Promise<CdpLease> => {
    const got = await port.cdp(ref);
    assert.equal("kind" in got, false, JSON.stringify(got));
    return got as CdpLease;
  };
  const press = (l: CdpLease, x = 60, y = 35) =>
    l.send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 }, id());
  const type = (l: CdpLease, text: string) => l.send("Input.insertText", { text }, id());
  const reasonOf = (value: unknown) => (value as { reason?: string }).reason;
  return { kit, manager, port, ref, tabId, seen, id, lease, press, type, reasonOf, guests, ...first };
}

it("keeps a person's keystrokes out of an agent's page and its lease alive", async () => {
  const h = await openAgentTab();
  const lease = await h.lease();
  // The agent's click is what moves the window's focus into its page, so the renderer is told to look again.
  const told = h.seen.count;
  await h.press(lease);
  assert.ok(h.seen.count > told);
  assert.equal(h.osKey(), false, "a letter meant for the composer");
  assert.equal(h.osKey({ key: "v", code: "KeyV", meta: true }), false, "a paste meant for the composer");
  assert.equal(h.osKey({ key: "Process", code: "KeyG", isComposing: true }), false, "a key of an IME syllable");
  assert.equal(h.seen.shielded, true, "the renderer knows it must give focus back");

  // Also in the middle of the agent's own input.
  let during = true;
  h.hooks.onSend = () => { during = h.osKey(); };
  await h.press(lease);
  assert.equal(during, false);

  assert.equal(h.seen.controller, "none");
  assert.equal(h.reasonOf(await h.type(lease, "agent text")), undefined, "the lease still sends");
  assert.ok(h.sent.some((call) => call.method === "insertText" && call.params["text"] === "agent text"));
  await h.manager.destroy();
});

it("does not take the agent's own late key echo for the person", async () => {
  const h = await openAgentTab();
  const lease = await h.lease();
  await lease.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 }, h.id());
  h.kit.clock.advance(AGENT_INPUT_ECHO_TTL_MS + 500);
  h.report({ kind: "key", key: "Tab", code: "Tab" });
  assert.equal(h.seen.controller, "none");
  assert.equal(h.reasonOf(await h.type(lease, "still mine")), undefined);
  await h.manager.destroy();
});

it("opens the keyboard on a click into the page, ends the lease with user_in_control, and returns the tab after a fresh observe", async () => {
  const h = await openAgentTab();
  const lease = await h.lease();
  h.mouseDown();
  assert.equal(h.seen.controller, "human", "the click itself takes over, before the page reports it");
  assert.equal(h.seen.shielded, false);
  assert.equal(h.osKey(), true);
  const before = h.sent.length;
  assert.equal(h.reasonOf(await h.type(lease, "too late")), "user_in_control");
  assert.equal(h.reasonOf(await h.port.cdp(h.ref)), "user_in_control");
  assert.equal(h.sent.slice(before).some((call) => call.params["text"] === "too late"), false, "nothing was sent");

  h.kit.clock.advance(HUMAN_TYPING_IDLE_MS);
  await flush();
  assert.equal(h.seen.controller, "none");
  assert.equal(h.osKey(), true, "the person may go on typing where they clicked until the agent acts again");
  h.kit.clock.advance(HUMAN_TYPING_IDLE_MS);
  await flush();
  const again = await h.lease();
  assert.equal(h.reasonOf(await h.type(again, "stale")), "stale_generation", "a fresh observe comes first");
  assert.equal(h.seen.shielded, true, "the agent's next step closes the keyboard");
  assert.equal(h.osKey(), false);
  await h.manager.destroy();
});

it("keeps the person's episode while they type in an embedded frame, whose keys the page never reports", async () => {
  const h = await openAgentTab();
  h.mouseDown();
  for (let i = 0; i < 4; i += 1) {
    h.kit.clock.advance(HUMAN_INPUT_IDLE_MS - 50);
    assert.equal(h.osKey(), true);
  }
  assert.equal(h.seen.controller, "human");
  assert.equal(h.reasonOf(await h.port.cdp(h.ref)), "user_in_control");
  await h.manager.destroy();
});

it("counts a later click into an embedded frame, which the page never reports", async () => {
  const h = await openAgentTab();
  h.mouseDown();
  h.kit.clock.advance(HUMAN_INPUT_IDLE_MS);
  await flush();
  assert.equal(h.seen.controller, "none");
  h.mouseDown({ x: 30, y: 90 });
  assert.equal(h.reasonOf(await h.port.cdp(h.ref)), "user_in_control");
  assert.equal(h.osKey(), true);
  await h.manager.destroy();
});

it("has the renderer look at the focus after agent presses that carry no echo", async () => {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  store.set("tab", { tabId: "tab", webContentsId: null, controller: "none" } as never);
  const keyboardShield = createAgentKeyboardShield({
    store, now: kit.port.now, isHeldByAgent: () => true, isTakenOver: () => false, isPersonActive: () => false,
  });
  const input = createGuestInput({ port: kit.port, store, keyboardShield });
  let told = 0;
  keyboardShield.subscribeStates(() => { told += 1; });
  const run = (method: string, params: Record<string, unknown>) =>
    input.withAgentInputInjection("tab", async () => undefined, agentInputOptionsForCdp(method, params)!);
  await run("Input.dispatchTouchEvent", { type: "touchStart" });
  const afterFirst = told;
  await run("Input.dispatchTouchEvent", { type: "touchMove" });
  await run("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1, y: 1 });
  assert.equal(told, afterFirst, "moves take no focus");
  await run("Input.dispatchTouchEvent", { type: "touchStart" });
  assert.equal(told, afterFirst + 1);
});

it("counts a person's click while the agent types, and never the agent's own click", async () => {
  const h = await openAgentTab();
  let lease = await h.lease();
  h.hooks.onSend = (method, params) => {
    if (method === "Input.dispatchMouseEvent") h.mouseDown({ x: params["x"], y: params["y"] });
  };
  await h.press(lease);
  h.report({ kind: "pointer", x: 60, y: 35, button: 0 });
  assert.equal(h.seen.controller, "none", "the agent's click stays the agent's");
  assert.equal(h.seen.shielded, true);

  delete h.hooks.onSend;
  lease = await h.lease();
  h.kit.clock.advance(AGENT_INPUT_ECHO_TTL_MS);
  Object.assign(h.guest.webContents, { insertText: async () => { h.mouseDown(); } });
  await h.type(lease, "long text");
  assert.equal(h.seen.controller, "human");
  assert.equal(h.osKey(), true);
  await h.manager.destroy();
});

it("tells the agent when IME text reached its page before focus went back", async () => {
  const h = await openAgentTab();
  const lease = await h.lease();
  h.report({ kind: "composition" });
  assert.equal(h.reasonOf(await h.type(lease, "x")), "user_in_control");
  assert.equal(h.seen.shielded, true, "a stray composition is no takeover");
  assert.equal(h.osKey(), false);
  await h.manager.destroy();
});

it("Take over holds the tab until the person hands it back and the agent claims it", async () => {
  const h = await openAgentTab();
  const lease = await h.lease();
  await h.manager.setExplicitHumanTakeover(h.tabId, true);
  assert.equal(h.seen.shielded, false);
  assert.equal(h.seen.controller, "human");
  assert.equal(h.osKey(), true);
  assert.equal(h.reasonOf(await h.type(lease, "x")), "user_in_control");
  h.kit.clock.advance(HUMAN_TYPING_IDLE_MS * 10);
  await flush();
  assert.equal(h.osKey(), true);
  assert.equal(h.reasonOf((await h.port.claimTab(h.id(), h.ref)).receipt), "user_in_control");

  await h.manager.setExplicitHumanTakeover(h.tabId, false);
  await flush();
  assert.equal(h.reasonOf(await h.port.cdp(h.ref)), "user_in_control", "handed back, not yet claimed");
  assert.equal((await h.port.claimTab(h.id(), h.ref)).claimed, true);
  assert.equal(h.seen.shielded, true);
  assert.equal(h.osKey(), false);
  await h.lease();
  await h.manager.destroy();
});

it("leaves the keyboard open when the page is replaced during a Take over", async () => {
  const h = await openAgentTab();
  await h.manager.setExplicitHumanTakeover(h.tabId, true);
  const next = makeGuest(502);
  h.guests.set(502, next);
  await h.manager.registerWebview(h.tabId, 502);
  assert.equal(next.osKey(), true);
  assert.equal(h.seen.shielded, false);
  await h.manager.destroy();
});

it("keeps local keys out while a paired person drives the tab, and their press is no local click", async () => {
  const h = await openAgentTab();
  const taken = await h.port.humanTakeControl!(h.ref);
  assert.equal("kind" in taken, false);
  h.hooks.onSend = (method, params) => {
    if (method !== "Input.dispatchMouseEvent" || params["type"] !== "mousePressed") return;
    h.mouseDown({ x: params["x"], y: params["y"] });
    // The page's report overtakes the reply to the press.
    h.report({ kind: "pointer", x: params["x"], y: params["y"], button: 0 });
  };
  const told = h.seen.count;
  const pressed = await h.port.humanInput!(h.ref, { type: "mouse", action: "down", x: 20, y: 20, button: "left", buttons: 1, clickCount: 1, modifiers: 0 });
  assert.ok(h.sent.some((call) => call.method === "Input.dispatchMouseEvent"), JSON.stringify(pressed));
  assert.ok(h.seen.count > told, "the renderer looks whether the press took the focus");
  assert.equal(h.seen.controller, "none", "remote control goes on");
  assert.equal(h.seen.shielded, true);
  assert.equal(h.osKey(), false);
  await h.manager.destroy();
});

it("lets the person scroll the agent's page without taking it over, also while a paired person drives it", async () => {
  const h = await openAgentTab();
  const lease = await h.lease();
  h.report({ kind: "wheel", x: 300, y: 200 });
  assert.equal(h.reasonOf(await h.type(lease, "still mine")), undefined);
  await h.port.humanTakeControl!(h.ref);
  h.report({ kind: "wheel", x: 300, y: 200 });
  assert.equal(h.seen.controller, "none");
  assert.equal(h.osKey(), false);
  await h.manager.destroy();
});

it("closes a keyboard an earlier click left open once a paired person uses the tab, by text alone too", async () => {
  const h = await openAgentTab();
  h.mouseDown();
  h.kit.clock.advance(HUMAN_INPUT_IDLE_MS);
  await flush();
  const refused = await h.port.humanInput!(h.ref, { type: "mouse", action: "move", x: 1, y: 1, button: "none", buttons: 0, clickCount: 0, modifiers: 0 });
  assert.equal(h.reasonOf(refused), "not_in_control");
  assert.equal(h.osKey({ type: "keyUp" }), true, "a viewer without control changes nothing");
  assert.equal("kind" in (await h.port.humanTakeControl!(h.ref)), false);
  assert.equal(h.osKey(), false);
  assert.equal(h.seen.shielded, true);
  await h.manager.destroy();
});

it("lets the person scroll after the tab went back to the agent by itself: that takes nothing over, and they may still type", async () => {
  const h = await openAgentTab();
  h.mouseDown();
  h.kit.clock.advance(HUMAN_INPUT_IDLE_MS - 50);
  h.report({ kind: "wheel", x: 300, y: 200 });
  h.kit.clock.advance(HUMAN_INPUT_IDLE_MS - 50);
  await flush();
  assert.equal(h.seen.controller, "human", "a scroll right after the click is part of it");
  h.kit.clock.advance(HUMAN_INPUT_IDLE_MS);
  await flush();
  assert.equal(h.seen.controller, "none");
  h.report({ kind: "wheel", x: 300, y: 200 });
  assert.equal(h.seen.controller, "none");
  assert.notEqual(h.reasonOf(await h.port.cdp(h.ref)), "user_in_control");
  h.mouseDown();
  h.kit.clock.advance(HUMAN_INPUT_IDLE_MS);
  await flush();
  h.report({ kind: "wheel", x: 300, y: 200 });
  assert.equal(h.osKey(), true, "the keyboard stays open where they clicked");
  assert.equal(h.seen.controller, "human", "typing takes the tab over again");
  await h.manager.destroy();
});

it("closes the keyboard when the page loses the focus, except during a Take over", async () => {
  const h = await openAgentTab();
  const blur = (): void => h.guest.listeners.get("blur")!({} as never);
  h.mouseDown();
  assert.equal(h.osKey({ type: "keyUp" }), true);
  blur();
  assert.equal(h.seen.shielded, true, "the renderer hears of it");
  assert.equal(h.osKey(), false, "a key typed after the focus went back to the app");
  h.mouseDown();
  assert.equal(h.osKey({ type: "keyUp" }), true, "the next click opens it again");
  await h.manager.setExplicitHumanTakeover(h.tabId, true);
  blur();
  assert.equal(h.osKey(), true);
  assert.equal(h.seen.shielded, false);
  await h.manager.destroy();
});

it("closes the keyboard with the agent's input, but not when held input is let go right after the person took over", async () => {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  let personActive = false;
  const keyboardShield = createAgentKeyboardShield({
    store, now: kit.port.now, isHeldByAgent: () => true, isTakenOver: () => false, isPersonActive: () => personActive,
  });
  const input = createGuestInput({ port: kit.port, store, keyboardShield });
  keyboardShield.personPressed("tab");
  personActive = true;
  await input.withAgentInputInjection("tab", async () => undefined, { kind: "any" });
  assert.equal(keyboardShield.shields("tab"), false);
  personActive = false;
  let during = false;
  await input.withAgentInputInjection("tab", async () => { during = keyboardShield.shields("tab"); }, { kind: "key" });
  assert.equal(during, true, "closed before the input goes out");
});

it("never tells the renderer to drop focus while a person's claimed tab goes back to them", async () => {
  const h = await openAgentTab();
  const mine = makeGuest(601);
  h.guests.set(601, mine);
  const id = runtimeTabIdFor("env-1:thr-shield", "mine")!;
  await h.manager.createTab(id);
  await h.manager.registerWebview(id, 601);
  const claimed = await h.port.claimPersonTab!(h.id(), { tabId: id, mentioned: true });
  assert.equal("kind" in claimed, false, JSON.stringify(claimed));
  await h.manager.setExplicitHumanTakeover(id, true);
  await h.manager.setExplicitHumanTakeover(id, false);
  const shielded: boolean[] = [];
  h.manager.subscribeStateChanges((tab, state) => { if (tab === id) shielded.push(state.keyboardShielded === true); });
  h.port.dispose();
  await flush();
  assert.equal(shielded.includes(true), false);
  await h.manager.destroy();
});

it("still gives app shortcuts to the app, find included, and none to the page", async () => {
  const h = await openAgentTab();
  h.manager.setForwardedShortcuts([
    { command: "preview.find", shortcut: { key: "f", metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, modKey: true } },
  ]);
  Object.assign(h.guest.webContents, { isFocused: () => true });
  assert.equal(h.osKey({ key: "f", code: "KeyF", meta: true }), false);
  assert.deepEqual(h.host.send.mock.calls.map((call) => call.arguments), [["desktop:menu-action", "preview.find"]]);
  assert.equal(h.osKey({ key: "r", code: "KeyR", meta: true }), false);
  assert.equal(h.guest.webContents.reload.mock.callCount(), 0, "the agent's page is not reloaded");
  await h.manager.destroy();
});

it("keeps the shield known to the renderer across a navigation and leaves a person's own tab alone", async () => {
  const h = await openAgentTab();
  await h.manager.navigate(h.tabId, "https://example.com/next");
  assert.equal(h.seen.shielded, true);
  const mine = makeGuest(601);
  h.guests.set(601, mine);
  const flags: unknown[] = [];
  h.manager.subscribeStateChanges((id, state) => { if (id === "tab_mine") flags.push(state.keyboardShielded); });
  await h.manager.createTab("tab_mine");
  await h.manager.registerWebview("tab_mine", 601);
  assert.equal(mine.osKey(), true);
  assert.deepEqual([...new Set(flags)], [undefined]);
  await h.manager.destroy();
});

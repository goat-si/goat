// Security & takeover guards: a person's keystrokes/paste never reach an agent's page until deliberate click/takeover.
import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { createPreviewManager } from "./Manager.ts";
import { HUMAN_TYPING_IDLE_MS } from "./Input.ts";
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
    guest, sent, hooks,
    osKey: (over: Partial<typeof KEY> = {}): boolean => {
      const preventDefault = mock.fn();
      guest.listeners.get("before-input-event")!({ preventDefault } as never, { ...KEY, ...over } as never);
      return preventDefault.mock.callCount() === 0;
    },
    mouseDown: (over: Record<string, unknown> = {}): void => {
      guest.listeners.get("before-mouse-event")!({ preventDefault: () => undefined } as never, { type: "mouseDown", button: "left", x: 40, y: 40, ...over } as never);
    },
  };
}

async function openAgentTab() {
  const kit = makeTestPort("darwin");
  const manager = createPreviewManager(kit.port, {
    egress: { dnsCheck: false },
    browserPartitions: { partitionOf: () => "persist:goat2-browser", has: () => true },
  });
  const first = makeGuest(501);
  kit.setFromId((id) => (id === 501 ? first.guest.webContents : null));
  let tabId = "";
  manager.subscribeAgentTabRequests((req) => {
    if (req.action !== "open") return;
    tabId = runtimeTabIdFor(req.threadKey, req.tabId)!;
    void manager.createTab(tabId).then(() => manager.registerWebview(tabId, 501));
  });
  const seen = { shielded: false, controller: "none" };
  manager.subscribeStateChanges((id, state) => {
    if (id !== tabId) return;
    seen.shielded = state.keyboardShielded === true;
    seen.controller = state.controller as string;
  });
  let seq = 0;
  const id = () => `${manager.automation.epoch}.host0123456789abcdef-1:${++seq}`;
  const port = manager.automation.portFor("env-1:thr-shield");
  const ref = (await port.openAgentTab({ requestId: id(), url: "https://example.com/" })) as AgentTabRef;
  assert.equal("kind" in ref, false, JSON.stringify(ref));
  const lease = async (): Promise<CdpLease> => (await port.cdp(ref)) as CdpLease;
  const press = (l: CdpLease) => l.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 60, y: 35, button: "left", buttons: 1, clickCount: 1 }, id());
  const type = (l: CdpLease, text: string) => l.send("Input.insertText", { text }, id());
  const reasonOf = (value: unknown) => (value as { reason?: string }).reason;
  return { kit, manager, port, ref, seen, lease, press, type, reasonOf, ...first };
}

it("keeps a person's keystrokes and paste out of an agent's page and keeps the lease alive", async () => {
  const h = await openAgentTab();
  const lease = await h.lease();
  await h.press(lease);
  assert.equal(h.osKey(), false);
  assert.equal(h.osKey({ key: "v", code: "KeyV", meta: true }), false);
  assert.equal(h.osKey({ key: "Process", code: "KeyG", isComposing: true }), false);
  assert.equal(h.seen.shielded, true);
  let during = true;
  h.hooks.onSend = () => { during = h.osKey(); };
  await h.press(lease);
  assert.equal(during, false);
  assert.equal(h.reasonOf(await h.type(lease, "agent text")), undefined);
  await h.manager.destroy();
});

it("opens the keyboard on a click into the page, ends the lease with user_in_control, and requires fresh observe to return", async () => {
  const h = await openAgentTab();
  const lease = await h.lease();
  h.mouseDown();
  assert.equal(h.seen.controller, "human");
  assert.equal(h.seen.shielded, false);
  assert.equal(h.osKey(), true);
  const before = h.sent.length;
  assert.equal(h.reasonOf(await h.type(lease, "too late")), "user_in_control");
  assert.equal(h.reasonOf(await h.port.cdp(h.ref)), "user_in_control");
  assert.equal(h.sent.slice(before).some((call) => call.params["text"] === "too late"), false);

  h.kit.clock.advance(HUMAN_TYPING_IDLE_MS * 2);
  await flush();
  const again = await h.lease();
  assert.equal(h.reasonOf(await h.type(again, "stale")), "stale_generation");
  assert.equal(h.seen.shielded, true);
  assert.equal(h.osKey(), false);
  await h.manager.destroy();
});

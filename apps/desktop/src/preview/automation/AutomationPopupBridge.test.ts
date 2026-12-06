import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { createManagedPopupRegistry, type ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { createTabStore } from "../TabLife.ts";
import { makeTestPort } from "../../test-fixtures/previewTestkit.ts";
import type { AgentTabRef } from "./AutomationPort.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD_A = "local:thread-a";
const THREAD_B = "local:thread-b";

function makeBaseState(tabId: string, webContentsId: number, url: string) {
  return {
    tabId,
    webContentsId,
    navStatus: { kind: "Success" as const, url, title: "App" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system" as const,
    audioMuted: false,
    audible: false,
    controller: "agent" as const,
    capturing: false,
    unresponsive: false,
    downloading: false,
    slowLoading: false,
    updatedAt: "2026-12-06T00:00:00.000Z",
  };
}

describe("B-P1-2: AutomationPopupBridge + ManagedPopupRegistry wiring", () => {
  it("lists thread-owned OAuth popups with secret redaction, enforces thread isolation, adopts on selectTab/adoptPopup, and closes cleanly", async () => {
    const store = createTabStore(makeTestPort("darwin").port);
    const registry = createManagedPopupRegistry();
    const adoptedCalls: string[] = [];
    let popupClosed = false;
    let popupDestroyedListener: (() => void) | undefined;

    const popupWc = {
      id: 901,
      isDestroyed: () => popupClosed,
      getURL: () => "https://accounts.example.com/oauth?token=ghp_123456789012345678901234567890123456",
      getTitle: () => "Sign in to Example",
      navigationHistory: { canGoBack: () => false, canGoForward: () => false },
      close: mock.fn(() => {
        popupClosed = true;
        popupDestroyedListener?.();
      }),
      once: (event: string, fn: () => void) => {
        if (event === "destroyed") popupDestroyedListener = fn;
      },
    } as unknown as Electron.WebContents;

    let tabCounter = 0;
    const ports = createAutomationPorts({
      epoch: EPOCH,
      newTabId: () => `tab-${++tabCounter}`,
      renderer: {
        open({ threadKey, tabId, url }) {
          const runtimeId = runtimeTabIdFor(threadKey, tabId) ?? "";
          const state = makeBaseState(runtimeId, 500 + tabCounter, url);
          store.set(runtimeId, state);
          store.emitIfCurrent(runtimeId, state);
          return true;
        },
        close: () => true,
      },
      tabs: {
        state: (id) => {
          const stored = store.get().get(id);
          if (stored) return stored;
          const popup = registry.getPopup(id);
          if (!popup || popup.webContents.isDestroyed()) return null;
          return makeBaseState(id, popup.webContents.id, popup.webContents.getURL());
        },
        subscribe: (listener) => store.subscribe(listener),
        navigate: async () => undefined,
        goBack: async () => undefined,
        goForward: async () => undefined,
        observeSources: async () => "unavailable",
        cdp: async () => "unavailable",
        listPopups: (openerTabId) => registry.listPopups(openerTabId),
        getPopup: (popupTabId) => registry.getPopup(popupTabId),
        adoptPopup: (popupTabId) => {
          adoptedCalls.push(popupTabId);
          registry.updatePopup?.(popupTabId, { adopted: true });
          return true;
        },
      },
    });

    const portA = ports.portFor(THREAD_A);
    const portB = ports.portFor(THREAD_B);
    const tabA = (await portA.openAgentTab({ requestId: `${EPOCH}.c:1`, url: "https://app.example.com" })) as AgentTabRef;
    await portB.openAgentTab({ requestId: `${EPOCH}.c:2`, url: "https://other.example.com" });

    // Register a managed popup opened by Thread A's tab.
    const popupRecord: ManagedPopupTabRecord = {
      tabId: "popup-oauth-1",
      openerTabId: tabA.tabId,
      openerOrigin: "https://app.example.com",
      url: "https://accounts.example.com/oauth?token=ghp_123456789012345678901234567890123456",
      webContents: popupWc,
      hidden: true,
      adopted: false,
      reveal: () => undefined,
      close: () => {
        popupClosed = true;
        popupDestroyedListener?.();
      },
    };
    registry.registerPopup(popupRecord);

    // 1. Thread A sees popup in both listTabs() and listPopups(), with secret query redacted.
    const listedA = await portA.listTabs();
    assert.ok(!("kind" in listedA));
    const popupEntry = listedA.tabs.find((t) => t.tabId === "popup-oauth-1");
    assert.ok(popupEntry, "listTabs must include thread-owned managed popup");
    assert.equal(popupEntry.isPopup, true);
    assert.equal(popupEntry.openerTabId, tabA.tabId);
    assert.equal(popupEntry.url, "https://accounts.example.com/oauth");
    assert.equal(popupEntry.title, "Sign in to Example");
    assert.equal(popupEntry.url.includes("ghp_123456789012345678901234567890123456"), false, "secret token must be redacted");

    const popupsA = await portA.listPopups?.();
    assert.ok(popupsA && !("kind" in popupsA));
    assert.equal(popupsA.popups.length, 1);
    assert.equal(popupsA.popups[0]?.tabId, "popup-oauth-1");

    // 2. Thread B MUST NOT see or adopt Thread A's popup.
    const listedB = await portB.listTabs();
    assert.ok(!("kind" in listedB));
    assert.equal(listedB.tabs.some((t) => t.tabId === "popup-oauth-1"), false);
    const adoptB = await portB.adoptPopup?.("popup-oauth-1");
    assert.ok(adoptB && "kind" in adoptB && adoptB.reason === "tab_closed");

    // 3. Thread A selects popup via selectTab({ url: "accounts.example.com" }) -> adopts & returns controllable AgentTabRef.
    const selected = await portA.selectTab({ url: "accounts.example.com" });
    assert.ok(!("kind" in selected), `selectTab must match thread-owned popup by masked URL, got: ${JSON.stringify(selected)} (popupEntry=${JSON.stringify(popupEntry)})`);
    assert.equal(selected.tabRef.tabId, "popup-oauth-1");
    assert.equal(selected.tabRef.threadId, THREAD_A);
    assert.deepEqual(adoptedCalls, ["popup-oauth-1"]);

    // 4. Closing adopted popup via closeAgentTab closes popup WebContents directly.
    const closeReceipt = await portA.closeAgentTab(`${EPOCH}.c:3`, selected.tabRef);
    assert.equal(closeReceipt.kind, "dispatched");
    assert.equal(popupClosed, true);

    ports.destroy();
  });
});

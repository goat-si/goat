import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it, mock } from "node:test";
import { createManagedPopupRegistry, type ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationTabSource } from "./AutomationPorts.ts";
import { readyCdpStub, state } from "./testing/automationPorts.test.harness.ts";
import { syntheticPopupTabState } from "./AutomationPopupBridge.ts";
import { createTabStore } from "../TabLife.ts";
import { makeTestPort } from "../../test-fixtures/previewTestkit.ts";
import type { AgentTabRef, AgentTabSummary, AutomationEvent, AutomationPort } from "./AutomationPort.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD_A = "local:thread-a";
const THREAD_B = "local:thread-b";

/** Popups are plain listTabs() entries; reads one by tabId. */
async function popupSummaryOf(port: Pick<AutomationPort, "listTabs">, tabId: string): Promise<AgentTabSummary | undefined> {
  const listed = await port.listTabs();
  assert.ok(!("kind" in listed), "listTabs refused: " + JSON.stringify(listed));
  return listed.tabs.find((tab) => tab.tabId === tabId);
}

function popupPorts(cdp: AutomationTabSource["cdp"] = async () => readyCdpStub()) {
  const store = createTabStore(makeTestPort("darwin").port);
  const registry = createManagedPopupRegistry();
  const adoptedCalls: string[] = [];
  let tabCounter = 0;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `tab-${++tabCounter}`,
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId) ?? "";
        const next = state(runtimeId, {
          webContentsId: 600 + tabCounter,
          navStatus: { kind: "Success", url, title: "App" },
          controller: "agent",
        });
        store.set(runtimeId, next);
        store.emitIfCurrent(runtimeId, next);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => {
        const stored = store.get().get(id);
        if (stored) return stored;
        const popup = registry.getPopup(id);
        return popup ? syntheticPopupTabState(popup) : null;
      },
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp,
      mainFrameLoaderId: async (id) => (id === "popup-lifecycle-1" ? "loader-popup-1" : "loader-opener-1"),
      mainFrameHistoryEntryId: async (id) => (id === "popup-lifecycle-1" ? 11 : 1),
      fillSecretField: async () => "ok",
      captureRedactedPng: async () => ({
        png: Uint8Array.from([0x89, 0x50, 0x4e, 0x47]),
        width: 100,
        height: 100,
        mimeType: "image/png" as const,
      }),
      listPopups: (openerTabId) => registry.listPopups(openerTabId),
      getPopup: (popupTabId) => registry.getPopup(popupTabId),
      adoptPopup: (popupTabId) => {
        adoptedCalls.push(popupTabId);
        registry.updatePopup?.(popupTabId, { adopted: true });
        return true;
      },
    },
  });
  return { ports, registry, adoptedCalls };
}

describe("B-P1-2: AutomationPopupBridge + ManagedPopupRegistry wiring", () => {
  it("lists thread-owned OAuth popups with secret redaction, enforces thread isolation, adopts on selectTab/adoptPopup, and closes cleanly", async () => {
    const { ports, registry, adoptedCalls } = popupPorts();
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

    // 1. Thread A sees the popup in listTabs(), with secret query redacted.
    const popupEntry = await popupSummaryOf(portA, "popup-oauth-1");
    assert.ok(popupEntry, "listTabs must include thread-owned managed popup");
    assert.equal(popupEntry.isPopup, true);
    assert.equal(popupEntry.openerTabId, tabA.tabId);
    assert.equal(popupEntry.url, "https://accounts.example.com/oauth");
    assert.equal(popupEntry.title, "Sign in to Example");
    assert.equal(popupEntry.url.includes("ghp_123456789012345678901234567890123456"), false, "secret token must be redacted");

    // 2. Thread B MUST NOT see or bind Thread A's popup.
    assert.equal(await popupSummaryOf(portB, "popup-oauth-1"), undefined);
    const adoptB = await portB.selectTab({ tabId: "popup-oauth-1" });
    assert.ok("kind" in adoptB && adoptB.reason === "tab_closed");
    assert.deepEqual(adoptedCalls, []);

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

  it("popup self-close triggers finalizeClosedTab (clears secret fence on same-origin tabs, ends CDP lease, emits closed state) and awaits focus emulation on cdp()", async () => {
    let popupClosed = false;
    let popupUrl = "https://accounts.example.com/login";
    let popupLoading = true;
    const popup = new EventEmitter();
    const emitPopup = popup.emit.bind(popup);
    const popupWc = Object.assign(popup, {
      id: 951,
      isDestroyed: () => popupClosed,
      getURL: () => popupUrl,
      getTitle: () => "Accounts Login",
      isLoadingMainFrame: () => popupLoading,
      navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    }) as unknown as Electron.WebContents;
    const popupRecord: ManagedPopupTabRecord = {
      tabId: "popup-lifecycle-1",
      openerTabId: "",
      openerOrigin: "https://accounts.example.com",
      url: popupUrl,
      webContents: popupWc,
      hidden: true,
      adopted: false,
      reveal: () => undefined,
      close: () => {
        popupClosed = true;
        emitPopup("destroyed");
      },
    };
    assert.equal(syntheticPopupTabState(popupRecord)?.navStatus.kind, "Loading");
    popupLoading = false;
    assert.equal(syntheticPopupTabState(popupRecord)?.navStatus.kind, "Success");

    // Gate Emulation.setFocusEmulationEnabled to verify port.cdp() awaits it before resolving.
    let focusEmulationResolved = false;
    const focus = Promise.withResolvers<void>();
    const cdpCommands: string[] = [];
    const { ports, registry } = popupPorts(async () => ({
      ...readyCdpStub(),
      send: async (method) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        cdpCommands.push(method);
        if (method === "Emulation.setFocusEmulationEnabled" && !focusEmulationResolved) {
          await focus.promise;
          focusEmulationResolved = true;
        }
        return {};
      },
    }));

    const portA = ports.portFor(THREAD_A);
    const events: AutomationEvent[] = [];
    portA.subscribe((event) => events.push(event));

    const openerRef = (await portA.openAgentTab({ requestId: `${EPOCH}.c:10`, url: "https://accounts.example.com/app" })) as AgentTabRef;
    registry.registerPopup({ ...popupRecord, openerTabId: openerRef.tabId });

    const adopted = await portA.selectTab({ tabId: "popup-lifecycle-1" });
    assert.ok(!("kind" in adopted));
    await Promise.resolve();
    await Promise.resolve();

    assert.ok(events.some((e) => e.kind === "state" && e.ref.tabId === "popup-lifecycle-1" && e.reset === "opened"));
    assert.ok(cdpCommands.includes("Network.enable"), "startLogs must auto-start on popup adoption");
    assert.ok(!cdpCommands.includes("Runtime.enable"), "an adopted popup's page cannot see a console client before logs() asks");

    // 2. Popup navigation bumps surfaceGeneration, updates scrubbed URL, and is reflected in listTabs().
    popupLoading = true;
    popupUrl = "https://accounts.example.com/consent?code=secret_oauth_code_123";
    emitPopup("did-navigate", {}, popupUrl);
    const keepRes = await portA.keepTab(`${EPOCH}.c:11`, adopted.tabRef, "oauth");
    assert.equal(keepRes.receipt.kind, "dispatched");
    const popupMid = await popupSummaryOf(portA, "popup-lifecycle-1");
    assert.equal(popupMid?.surfaceGeneration, 2);
    assert.equal(popupMid?.kept, true);
    assert.equal(popupMid?.loading, true);
    assert.equal(popupMid?.navPhase, "loading");
    assert.equal(popupMid?.url, "https://accounts.example.com/consent");

    popupLoading = false;
    emitPopup("did-navigate-in-page", {}, "https://accounts.example.com/consent#done");
    assert.equal((await popupSummaryOf(portA, "popup-lifecycle-1"))?.surfaceGeneration, 3);

    // 3. cdp() awaits Emulation.setFocusEmulationEnabled({ enabled: true }) before resolving the lease.
    let leaseSettled = false;
    const leasePromise = portA.cdp(adopted.tabRef).then((res) => {
      leaseSettled = true;
      return res;
    });
    await Promise.resolve();
    await Promise.resolve();
    assert.equal(leaseSettled, false, "cdp() must wait for Emulation.setFocusEmulationEnabled before resolving");
    focus.resolve();
    const lease = await leasePromise;
    assert.ok(!("kind" in lease), "expected live CDP lease");
    assert.equal(focusEmulationResolved, true);

    // 4. Fill secret in popup -> fences same-origin opener tab's capturePng.
    const fillRes = await portA.fillSecret(`${EPOCH}.c:12`, adopted.tabRef, { origin: "https://accounts.example.com" }, "top_secret_pw_999");
    assert.equal(fillRes.kind, "dispatched");
    const fencedOpenerShot = await portA.capturePng(openerRef);
    assert.ok("kind" in fencedOpenerShot && fencedOpenerShot.reason === "redaction_refused", "opener must be fenced while secret-filled popup is alive");
    cdpCommands.length = 0;
    const imported = await portA.importLocalStorage?.(adopted.tabRef, { expectedOrigin: "https://accounts.example.com", entries: [{ key: "k", value: "v" }] });
    assert.ok(imported && "kind" in imported && imported.reason === "redaction_refused", "no script runs on a page a secret was filled into");
    const pasted = await portA.pasteVirtualClipboard?.(adopted.tabRef, { text: "hello" });
    assert.ok(pasted && "kind" in pasted && pasted.reason === "redaction_refused");
    assert.ok(!cdpCommands.includes("Runtime.evaluate"));

    // 5. Popup self-closes (destroyed) -> finalizeClosedTab clears fence, ends active CDP lease, emits reset:"closed", and detaches nav listeners.
    popupClosed = true;
    emitPopup("destroyed");
    await Promise.resolve();
    await Promise.resolve();

    assert.ok(events.some((e) => e.kind === "state" && e.ref.tabId === "popup-lifecycle-1" && e.reset === "closed"));
    assert.ok(events.some((e) => e.kind === "lease_lost" && e.ref.tabId === "popup-lifecycle-1" && e.reason === "tab_closed"));
    assert.equal(popup.listenerCount("did-navigate"), 0);
    assert.equal(popup.listenerCount("did-navigate-in-page"), 0);

    const unfencedOpenerShot = await portA.capturePng(openerRef);
    assert.ok(!("kind" in unfencedOpenerShot), `opener screenshot must succeed once secret-filled popup self-closes, got ${JSON.stringify(unfencedOpenerShot)}`);

    ports.destroy();
  });

  it("P1-1: fails closed on authorizedLoopbackOrigin when openerTab is missing or not loopback-authorized", async () => {
    const { createAutomationPopupActions } = await import("./AutomationPopupBridge.ts");
    const { createDeliverySessions } = await import("./DeliverySession.ts");
    const agentTabs = new Map<string, import("./AutomationPopupBridge.ts").PopupBridgeTabRecord>();
    agentTabs.set("runtime-opener-external", {
      threadKey: "env:t-loopback",
      tabId: "bare-opener-external",
      origin: "agent",
      generation: 1,
      controller: "agent",
      surfaceGeneration: 1,
      humanInputActive: false,
      webContentsId: 90,
      authorizedLoopbackOrigin: null,
      inFlightAgentNavOrigin: null,
      kept: false,
      closed: false,
      url: "https://external.example.com",
      seen: true,
    });
    function loopbackPopup(tabId: string, openerTabId: string, id: number, path: string) {
      const url = "http://127.0.0.1:4321/" + path;
      return {
        tabId, openerTabId, url, openerOrigin: "https://external.example.com",
        webContents: {
          id, isDestroyed: () => false, getURL: () => url, getTitle: () => path, once: () => undefined,
        } as unknown as Electron.WebContents,
        adopted: false,
        hidden: true,
        reveal: () => undefined,
        close: () => undefined,
      };
    }
    const popupRecord = loopbackPopup("runtime-opener-external:popup:1", "bare-opener-external", 91, "callback");
    const orphanPopup = loopbackPopup("orphan:popup:2", "missing-opener", 92, "orphan");
    const sessions = createDeliverySessions({ redactText: (t) => t, replacement: "•••" });
    const actions = createAutomationPopupActions(
      {
        threadKey: "env:t-loopback",
        isDisposed: () => false,
        agentTabs,
        sessions,
        refOf: (tabId, tab) => ({ threadId: tab.threadKey, tabId, generation: tab.generation }),
        listPopups: () => [popupRecord, orphanPopup],
        getPopup: (id) => (id === popupRecord.tabId ? popupRecord : id === orphanPopup.tabId ? orphanPopup : undefined),
        adoptPopup: () => true,
      },
      {
        listTabs: async () => ({ tabs: [] }),
        selectTab: async () => ({ kind: "refused", reason: "tab_closed", message: "none", nothingSent: true }),
      },
    );
    const adopted = await actions.selectTab({ tabId: popupRecord.tabId });
    assert.ok(!("kind" in adopted));
    assert.equal(
      agentTabs.get(popupRecord.tabId)?.authorizedLoopbackOrigin,
      null,
      "popup whose opener matched via bare tabId without loopback authorization must NOT self-grant loopback",
    );
    // Orphan popup whose opener does not exist in agentTabs is not owned by this thread -> refused tab_closed.
    const orphanRes = await actions.selectTab({ tabId: orphanPopup.tabId });
    assert.ok("kind" in orphanRes && orphanRes.reason === "tab_closed");
  });
});

// Security guard: popup bridge fails closed on authorizedLoopbackOrigin and orphan popup thread isolation.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createAutomationPopupActions, type PopupBridgeTabRecord } from "./AutomationPopupBridge.ts";
import { createDeliverySessions } from "./DeliverySession.ts";

describe("AutomationPopupBridge security", () => {
  it("P1-1: fails closed on authorizedLoopbackOrigin when openerTab is missing or not loopback-authorized", async () => {
    const agentTabs = new Map<string, PopupBridgeTabRecord>();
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
        webContents: { id, isDestroyed: () => false, getURL: () => url, getTitle: () => path, once: () => undefined } as unknown as Electron.WebContents,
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
    assert.equal(agentTabs.get(popupRecord.tabId)?.authorizedLoopbackOrigin, null);
    const orphanRes = await actions.selectTab({ tabId: orphanPopup.tabId });
    assert.ok("kind" in orphanRes && orphanRes.reason === "tab_closed");
  });
});

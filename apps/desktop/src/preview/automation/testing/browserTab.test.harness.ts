import type { TestContext } from "node:test";
import { createTabStore } from "../../TabLife.ts";
import { makeTestPort } from "../../../test-fixtures/previewTestkit.ts";
import { createAutomationPorts, runtimeTabIdFor, type AgentTabRenderer, type AutomationTabSource } from "../AutomationPorts.ts";
import { readyCdpStub, state } from "./automationPorts.test.harness.ts";

export function loaded(id: string, webContentsId: number, url: string, title: string) {
  return state(id, {
    webContentsId, navStatus: { kind: "Success", url, title }, controller: "agent",
    unresponsive: false, downloading: false, slowLoading: false, updatedAt: "2026-12-07T00:00:00.000Z",
  });
}

// Drive the real tab store. Evaluation queues the WebContents attachment after the open request.
export function rendererTab(t: TestContext, epoch: string, tabId: string, webContentsId: number, title: string,
  tabs: Partial<AutomationTabSource>, close: AgentTabRenderer["close"] = () => true, deferred = false) {
  const store = createTabStore(makeTestPort("darwin").port);
  const ports = createAutomationPorts({
    epoch, newTabId: () => tabId,
    renderer: {
      open(request) {
        const id = runtimeTabIdFor(request.threadKey, request.tabId)!;
        const current = loaded(id, webContentsId, request.url, title);
        const attach = () => {
          store.set(id, current);
          store.emitIfCurrent(id, current);
        };
        if (deferred) queueMicrotask(attach);
        else attach();
        return true;
      },
      close,
    },
    tabs: {
      state: id => store.get().get(id) ?? null,
      subscribe: listener => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp: async () => readyCdpStub(),
      ...tabs,
    },
  });
  t.after(() => ports.destroy());
  return { store, ports };
}

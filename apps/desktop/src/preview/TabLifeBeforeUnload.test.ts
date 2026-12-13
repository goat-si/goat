import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { makeListenedWebContents } from "../test-fixtures/previewTestkit.ts";

it("#5783: person tabs and their popups ask onBeforeUnload whatever has focus; agent tabs leave without asking until a person takes over", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const personGuest = makeListenedWebContents(301);
  const agentGuest = makeListenedWebContents(302);
  let personWindowOpenHandler: ((details: Record<string, unknown>) => Record<string, unknown>) | undefined;
  // Focus is in GOAT's own toolbar or a popup: neither the main window nor the page has it.
  const hostWebContents = {};
  for (const guest of [personGuest, agentGuest]) {
    Object.assign(guest.webContents, {
      removeAllListeners: mock.fn(),
      hostWebContents,
      isFocused: () => false,
      getURL: () => "http://127.0.0.1:48991/beforeunload?human=1",
    });
  }
  const unfocusedMainWindow = { webContents: hostWebContents, isDestroyed: () => false, isMinimized: () => false, isVisible: () => true, isFocused: () => false };
  Object.assign(personGuest.webContents, {
    setWindowOpenHandler: (fn: (details: Record<string, unknown>) => Record<string, unknown>) => {
      personWindowOpenHandler = fn;
    },
  });
  kit.setFromId((id) => (id === 301 ? personGuest.webContents : id === 302 ? agentGuest.webContents : undefined));
  const asked: Array<{ tabId: string | undefined; webContentsId: number }> = [];
  let leave = false;
  const life = createTabLife({
    port: kit.port,
    store,
    control: {
      attachGuestLifecycle: () => () => {},
      restoreControlSession: async () => {},
      detachControlSession: async () => {},
      ensureControlSession: async () => ({}),
    } as never,
    input: { attach: () => () => {}, syncMenuShortcuts: () => {} } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => {} } as never,
    mainWindow: () => unfocusedMainWindow as never,
    isAgentTab: (id) => id === "tab-agent",
    onBeforeUnload: ({ tabId, webContentsId }) => {
      asked.push({ tabId, webContentsId });
      return leave;
    },
  });
  await life.createTab("tab-person");
  await life.registerWebview("tab-person", 301);
  await life.createTab("tab-agent");
  await life.registerWebview("tab-agent", 302);
  const unload = (guest: ReturnType<typeof makeListenedWebContents>): number => {
    const prevent = mock.fn();
    (guest.listeners as unknown as Map<string, (...args: unknown[]) => void>).get("will-prevent-unload")?.({ preventDefault: prevent });
    return prevent.mock.callCount();
  };

  assert.equal(unload(personGuest), 0, "Cancel keeps the person's dirty page");
  leave = true;
  assert.equal(unload(personGuest), 1, "Leave navigates");
  assert.equal(unload(agentGuest), 1, "an agent tab leaves without asking");
  assert.deepEqual(asked, [
    { tabId: "tab-person", webContentsId: 301 },
    { tabId: "tab-person", webContentsId: 301 },
  ]);

  store.update("tab-agent", { controller: "human" });
  leave = false;
  assert.equal(unload(agentGuest), 0, "after a takeover the person decides");
  assert.deepEqual(asked.at(-1), { tabId: "tab-agent", webContentsId: 302 });

  // A popup the person's page opened asks too.
  assert.ok(personWindowOpenHandler);
  personWindowOpenHandler({ url: "http://127.0.0.1:48991/editor", disposition: "new-window", features: "width=500,height=600" });
  const popupGuest = makeListenedWebContents(401);
  Object.assign(popupGuest.webContents, { removeAllListeners: mock.fn(), isFocused: () => false, getURL: () => "http://127.0.0.1:48991/editor" });
  const popupWindow = {
    webContents: popupGuest.webContents,
    isDestroyed: () => false,
    destroy: mock.fn(),
    once: mock.fn(),
    off: mock.fn(),
    show: mock.fn(),
  };
  personGuest.listeners.get("did-create-window")?.(popupWindow as never);
  const before = asked.length;
  assert.equal(unload(popupGuest), 0, "Cancel keeps the popup's page");
  assert.equal(asked.length, before + 1, "the popup asked the person");
  assert.equal(asked.at(-1)?.webContentsId, 401);
});

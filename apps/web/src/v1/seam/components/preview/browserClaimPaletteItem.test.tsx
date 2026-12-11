// @vitest-environment jsdom
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { ThreadId } from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { Goat2DesktopBridge } from "../../../../env.d.ts";
import { webT } from "../../../../i18n/index.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";
import {
  clearPalettePortStateForTests,
  installPalettePort,
  type PaletteHostPort,
} from "../../goat2/palette/palettePort";
import { browserClaimPaletteItem } from "./browserClaimPaletteItem";

function makePalettePort(activeThreadId: string | null, connected = true): PaletteHostPort {
  return {
    browse: async () => ({ error: { message: "unused" } }),
    openProjectFolder: async () => ({ error: "unused" }),
    cards: () => ({}),
    openThread: () => undefined,
    openNewThread: () => undefined,
    openBot: () => undefined,
    projectsUnavailable: () => null,
    searcher: null,
    connected,
    bots: [],
    activeThreadId,
  };
}

function installPreviewBridge(): void {
  const desktop: Goat2DesktopBridge = {
    platform: "darwin",
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
    preview: {} as NonNullable<Goat2DesktopBridge["preview"]>,
  };
  window.goat2Desktop = desktop;
}

describe("FA-P1-2: browserClaimPaletteItem", () => {
  beforeEach(() => {
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    clearPalettePortStateForTests();
    useRightPanelStore.setState({ byThreadKey: {} });
  });

  afterEach(() => {
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    clearPalettePortStateForTests();
    useRightPanelStore.setState({ byThreadKey: {} });
  });

  it("stays disabled in web-only mode without the desktop preview bridge", async () => {
    const item = browserClaimPaletteItem();
    expect(item.value).toBe("action:browser-claim");
    expect(item.title).toBe(webT("preview.claimTabTitle"));
    expect(item.disabled).toBe(true);
    expect(item.description).toBe(webT("preview.notAvailableYet"));

    await item.run();
    expect(useRightPanelStore.getState().byThreadKey).toEqual({});
  });

  it("stays disabled when window.goat2Desktop is present without preview runtime", async () => {
    window.goat2Desktop = {
      platform: "darwin",
      revealWindow: async () => undefined,
      setNotificationBadge: async () => undefined,
    };

    const item = browserClaimPaletteItem();
    expect(item.disabled).toBe(true);
    expect(item.description).toBe(webT("preview.notAvailableYet"));

    await item.run();
    expect(useRightPanelStore.getState().byThreadKey).toEqual({});
  });

  it("re-enables when GOAT 2 browser runtime is available and opens the built-in browser panel for the active thread", async () => {
    installPreviewBridge();
    installPalettePort(makePalettePort("thread-42"));

    const item = browserClaimPaletteItem();
    expect(item.disabled).not.toBe(true);
    expect(item.description).toBeUndefined();

    await item.run();

    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("thread-42"));
    const panelState = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
    expect(panelState.isOpen).toBe(true);
    expect(panelState.activeSurfaceId).toBe("browser:new");
    expect(panelState.surfaces.some((surface) => surface.kind === "preview")).toBe(true);
  });

  it("focuses an existing browser tab on the active thread instead of creating a duplicate placeholder", async () => {
    installPreviewBridge();
    installPalettePort(makePalettePort("thread-99"));
    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("thread-99"));
    useRightPanelStore.getState().openBrowser(ref, "tab-existing");
    useRightPanelStore.getState().close(ref);

    const item = browserClaimPaletteItem();
    expect(item.disabled).not.toBe(true);

    await item.run();

    const panelState = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
    expect(panelState.isOpen).toBe(true);
    expect(panelState.activeSurfaceId).toBe("browser:tab-existing");
    expect(panelState.surfaces.filter((surface) => surface.kind === "preview")).toHaveLength(1);
  });

  it("falls back safely to the new-thread panel when no active thread is set", async () => {
    installPreviewBridge();

    const item = browserClaimPaletteItem();
    await item.run();

    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("goat2-new-thread"));
    const panelState = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
    expect(panelState.isOpen).toBe(true);
    expect(panelState.activeSurfaceId).toBe("browser:new");
  });

  it("enables over Web WS without the desktop bridge while the host is connected and opens the thread's Browser panel", async () => {
    installPalettePort(makePalettePort("thread-ws"));

    const item = browserClaimPaletteItem();
    expect(item.disabled).not.toBe(true);
    expect(item.description).toBeUndefined();

    await item.run();

    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("thread-ws"));
    const panelState = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
    expect(panelState.isOpen).toBe(true);
    expect(panelState.activeSurfaceId).toBe("browser:new");
  });

  it("stays disabled over Web WS while the host is disconnected and there is no desktop bridge", async () => {
    installPalettePort(makePalettePort("thread-ws", false));

    const item = browserClaimPaletteItem();
    expect(item.disabled).toBe(true);
    expect(item.description).toBe(webT("preview.notAvailableYet"));

    await item.run();
    expect(useRightPanelStore.getState().byThreadKey).toEqual({});
  });
});

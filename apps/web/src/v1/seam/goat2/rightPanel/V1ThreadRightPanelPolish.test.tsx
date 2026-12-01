// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

if (typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}

if (typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

const contextMenuShow = vi.fn<(...args: unknown[]) => Promise<string | null>>();

vi.mock("../../localApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../localApi")>();
  return {
    ...actual,
    readLocalApi: () => ({
      ...actual.readLocalApi(),
      contextMenu: { show: contextMenuShow },
    }),
  };
});

vi.mock("../files/V1FilesSurface", () => ({
  V1FilesSurface: () => <div data-mock-files="" />,
}));

import { shortcutLabelForCommand } from "../../../keybindings";
import { registerTerminalFocusTarget } from "../../../lib/terminalFocus";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { ToastProvider, toastManager } from "../../../components/ui/toast";
import { V1Boundary } from "../../V1Boundary";
import {
  applyPreviewDesktopState,
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
} from "../../previewStateStore";
import {
  rightPanelThreadRef,
  toggleThreadRightPanel,
  V1ThreadRightPanel,
} from "./V1ThreadRightPanel";

const THREAD = "stream4-right-panel-polish";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  const tabIds = Object.keys(readGoat2ThreadBrowser(ref).tabs);
  removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, tabIds);
  contextMenuShow.mockReset();
  vi.restoreAllMocks();
});

function mountRightPanel() {
  const row = document.createElement("div");
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    act(() => root.unmount());
    row.remove();
  });
  act(() => {
    root.render(
      <V1Boundary>
        <ToastProvider />
        <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/stream4" container={row} />
      </V1Boundary>,
    );
  });
  return row;
}

describe("V1ThreadRightPanel polish", () => {
  it("duplicates a browser tab with its current URL from the tab context menu", async () => {
    openGoat2BrowserTab(ref, "src-tab", "https://duplicate.test/page");
    applyPreviewDesktopState(ref, "src-tab", {
      hasWebContents: true,
      navStatus: { _tag: "Success", url: "https://duplicate.test/live", title: "Live Page" },
      canGoBack: false,
      canGoForward: false,
      loading: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "none",
      favicon: null,
    });
    useRightPanelStore.getState().openBrowser(ref, "src-tab");
    const row = mountRightPanel();

    contextMenuShow.mockResolvedValueOnce("duplicate");
    const tab = row.querySelector<HTMLElement>('[role="tab"]')!;
    await act(async () => {
      tab.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
      await Promise.resolve();
    });

    const menuItems = contextMenuShow.mock.calls[0]?.[0] as Array<{ id: string; disabled?: boolean }>;
    const duplicateItem = menuItems.find((item) => item.id === "duplicate");
    expect(duplicateItem).toBeDefined();
    expect(duplicateItem?.disabled).toBe(false);

    const state = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
    const previewSurfaces = state.surfaces.filter((s) => s.kind === "preview");
    expect(previewSurfaces).toHaveLength(2);
    const dupSurface = previewSurfaces.find((s) => s.resourceId !== "src-tab");
    expect(dupSurface?.resourceId).toBeTruthy();
    expect(readGoat2ThreadBrowser(ref).tabs[dupSurface!.resourceId!]?.url).toBe(
      "https://duplicate.test/live",
    );
    expect(state.activeSurfaceId).toBe(dupSurface?.id);
  });

  it("shows a success or error toast on file tab Copy path", async () => {
    useRightPanelStore.getState().openFile(ref, "src/index.ts");
    const row = mountRightPanel();
    const toastSpy = vi.spyOn(toastManager, "add");

    const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const tab = row.querySelector<HTMLElement>('[role="tab"]')!;
    contextMenuShow.mockResolvedValueOnce("copy-path");
    await act(async () => {
      tab.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith("src/index.ts");
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({ type: "success", title: "Path copied", description: "src/index.ts" }),
    );

    toastSpy.mockClear();
    contextMenuShow.mockResolvedValueOnce("copy-path");
    await act(async () => {
      tab.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({ type: "error", title: "Failed to copy path", description: "denied" }),
    );
  });

  it("focuses the terminal when activating a terminal tab or reopening the right panel onto one", () => {
    const store = useRightPanelStore.getState();
    store.openTerminal(ref, "term-1");
    store.open(ref, "files");

    const focusSpy = vi.fn(() => true);
    cleanups.push(
      registerTerminalFocusTarget({
        threadRef: ref,
        terminalId: "term-1",
        focus: focusSpy,
      }),
    );

    const row = mountRightPanel();
    const termTab = row.querySelectorAll<HTMLElement>('[role="tab"]')[0]!;
    act(() => {
      termTab.click();
    });
    expect(focusSpy).toHaveBeenCalledTimes(1);

    // Close panel, then reopen via toggleThreadRightPanel -> focuses active terminal tab.
    focusSpy.mockClear();
    act(() => {
      toggleThreadRightPanel(THREAD);
    });
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).isOpen).toBe(false);
    expect(focusSpy).not.toHaveBeenCalled();

    act(() => {
      toggleThreadRightPanel(THREAD);
    });
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).isOpen).toBe(true);
    expect(focusSpy).toHaveBeenCalledTimes(1);
  });

  it("passes the resolved rightPanel.toggle shortcut label to PanelLayoutControls", async () => {
    const expectedShortcut = shortcutLabelForCommand(DEFAULT_RESOLVED_KEYBINDINGS, "rightPanel.toggle");
    expect(expectedShortcut).toBeTruthy();

    useRightPanelStore.getState().open(ref, "files");
    const row = mountRightPanel();
    const toggleBtn = row.querySelector<HTMLButtonElement>("[data-right-panel-toggle]");
    expect(toggleBtn).not.toBeNull();
    // Base UI TooltipTrigger opens on focus-visible / pointer enter; focus the wrapper trigger and check tooltip text.
    const triggerSpan = toggleBtn!.parentElement!;
    await act(async () => {
      triggerSpan.dispatchEvent(new PointerEvent("pointerenter", { bubbles: true, pointerType: "mouse" }));
      triggerSpan.dispatchEvent(new MouseEvent("mouseenter", { bubbles: true }));
      toggleBtn!.focus();
      await new Promise((resolve) => setTimeout(resolve, 650));
    });
    const tooltip = document.querySelector<HTMLElement>('[data-slot="tooltip-popup"]');
    expect(tooltip?.textContent).toBe(`Toggle right panel (${expectedShortcut})`);
  });
});

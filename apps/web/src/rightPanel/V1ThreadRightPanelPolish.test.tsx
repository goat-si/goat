// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { setWebLocaleForTest } from "../i18n/index.ts";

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
const dialogsConfirm = vi.fn<(...args: unknown[]) => Promise<boolean>>();

vi.mock("../localApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../localApi")>();
  return {
    ...actual,
    readLocalApi: () => {
      const api = actual.readLocalApi();
      return {
        ...api,
        contextMenu: { show: contextMenuShow },
        dialogs: { ...api?.dialogs, confirm: dialogsConfirm },
      };
    },
  };
});

vi.mock("../files/V1FilesSurface", () => ({
  V1FilesSurface: () => <div data-mock-files="" />,
}));

import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { installTerminalHost } from "../state/terminal";
import { shortcutLabelForCommand } from "../keybindings";
import { registerTerminalFocusTarget } from "../lib/terminalFocus";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { toastManager } from "../components/ui/toast";
import { AppToastProvider } from "../popup/AppToasts.tsx";
import { V1Boundary } from "../V1Boundary";
import {
  applyPreviewDesktopState,
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
} from "../previewStateStore";
import {
  rightPanelThreadRef,
  toggleThreadRightPanel,
  V1ThreadRightPanel,
  type V1ThreadRightPanelProps,
} from "./V1ThreadRightPanel";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import type { ThreadCard } from "@goat2/contracts-rs";

const THREAD = "stream4-right-panel-polish";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  const tabIds = Object.keys(readGoat2ThreadBrowser(ref).tabs);
  removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, tabIds);
  contextMenuShow.mockReset();
  dialogsConfirm.mockReset();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountRightPanel(extraProps: Partial<V1ThreadRightPanelProps> = {}, client?: HostClient) {
  const row = document.createElement("div");
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    act(() => root.unmount());
    row.remove();
  });
  const body = (
    <V1Boundary>
      <AppToastProvider />
      <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/stream4" container={row} {...extraProps} />
    </V1Boundary>
  );
  act(() => {
    root.render(client ? <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{body}</HostProvider> : body);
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
    } as unknown as Parameters<typeof applyPreviewDesktopState>[2]);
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

  it("removes the Right Panel Archive header icon button and places Archived · N cleanly inside the side-chat overflow menu with EN/KO copy", async () => {
    const parent = thread_card__example as unknown as ThreadCard;
    const liveSide = {
      ...parent,
      id: "side-live-1",
      title: "Side 1",
      sideChatOf: parent.id,
      archivedAt: null,
      latestAnswerExcerpt: "Check why retry backoff doubles twice on reconnect when offline",
    } as unknown as ThreadCard;
    const archivedSide = {
      ...parent,
      id: "side-arch-2",
      title: "Side 2",
      sideChatOf: parent.id,
      archivedAt: "2026-12-01T10:00:00.000Z",
      latestAnswerExcerpt: "Compare SQLite WAL checkpoint frequency across desktop build profiles",
    } as unknown as ThreadCard;
    useRightPanelStore.getState().openSideChat(ref, { threadId: "side-live-1", title: "Side 1" });
    const restored: Array<{ threadId: string; label: string }> = [];
    const row = mountRightPanel({
      sideChat: (id) => <div data-side={id} />,
      sideChatParent: {
        card: parent,
        cards: { [parent.id]: parent, [liveSide.id]: liveSide, [archivedSide.id]: archivedSide },
      },
      onRestoreSideChat: (threadId, label) => restored.push({ threadId, label }),
    });

    const tab = row.querySelector<HTMLElement>('[role="tab"]')!;
    expect(tab.getAttribute("aria-label")).toBe("Side 1");

    // No Archive icon button in the Right Panel header bar.
    expect(row.querySelector("[data-side-chat-archive-trigger]")).toBeNull();

    // Overflow trigger lives inside the side-chat view and contains "Archived · 1".
    const overflowTrigger = row.querySelector<HTMLButtonElement>("[data-side-chat-overflow-trigger]")!;
    expect(overflowTrigger).not.toBeNull();
    await act(async () => {
      overflowTrigger.click();
      await Promise.resolve();
    });

    const archivedToggle = document.querySelector<HTMLButtonElement>("[data-side-chat-archived-toggle]")!;
    expect(archivedToggle).not.toBeNull();
    expect(archivedToggle.textContent).toContain("Archived · 1");

    // Localizes cleanly in Korean.
    act(() => setWebLocaleForTest("ko"));
    expect(archivedToggle.textContent).toContain("보관됨 · 1");
    act(() => setWebLocaleForTest("en"));

    await act(async () => {
      archivedToggle.click();
      await Promise.resolve();
    });

    const drawer = document.querySelector<HTMLElement>("[data-side-chat-archive-drawer]");
    expect(drawer).not.toBeNull();
    const item = drawer!.querySelector<HTMLButtonElement>('[data-archived-side-chat="side-arch-2"]')!;
    expect(item.textContent).toContain("Side 2");
    expect(item.textContent).toContain("Compare SQLite WAL checkpoint frequency…");

    await act(async () => {
      item.click();
    });
    expect(restored).toEqual([{ threadId: "side-arch-2", label: "Side 2" }]);
  });

  it("defers side-chat batch close until live-PTY confirmation resolves true on Close Others, Close to Right, and Close All", async () => {
    const sent: ClientFrame[] = [];
    const receivers = new Set<(frame: HostFrame) => void>();
    const transport: Transport = {
      state: "open",
      send: (frame) => { sent.push(frame); },
      onFrame: (receive) => { receivers.add(receive); return () => { receivers.delete(receive); }; },
      onState: () => () => {},
      close: () => {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    cleanups.push(installTerminalHost(client));

    const store = useRightPanelStore.getState();
    store.open(ref, "files");
    store.openTerminal(ref, "t-live");
    store.openSideChat(ref, { threadId: "side-1", title: "Side 1" });

    const onCloseSideChats = vi.fn();
    const row = mountRightPanel({ sideChat: (id) => <div data-side={id} />, onCloseSideChats }, client);
    const listReq = sent.find((frame) => frame.type === "terminal_list") as { reqId: string };
    await act(async () => {
      for (const receive of receivers) {
        receive({ type: "command_result", reqId: listReq.reqId, ok: true, value: {
          terminals: [{ terminalId: "t-live", threadId: THREAD, cwd: "/tmp/stream4", argv: ["sh"], title: "Shell live", cols: 80, rows: 24, live: true }],
        } } as HostFrame);
      }
      await Promise.resolve();
    });

    const triggerMenu = async (menuId: "close-others" | "close-to-right" | "close-all") => {
      contextMenuShow.mockResolvedValueOnce(menuId);
      const filesTab = row.querySelectorAll<HTMLElement>('[role="tab"]')[0]!;
      await act(async () => {
        filesTab.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
        for (let i = 0; i < 6; i++) await Promise.resolve();
      });
    };

    dialogsConfirm.mockResolvedValue(false);
    for (const action of ["close-others", "close-to-right", "close-all"] as const) {
      await triggerMenu(action);
      expect(onCloseSideChats).not.toHaveBeenCalled();
      expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces).toHaveLength(3);
      expect(sent.filter((frame) => frame.type === "terminal_close")).toEqual([]);
    }
    expect(dialogsConfirm).toHaveBeenCalledTimes(3);

    dialogsConfirm.mockResolvedValueOnce(true);
    await triggerMenu("close-to-right");
    expect(onCloseSideChats).toHaveBeenCalledTimes(1);
    expect(onCloseSideChats).toHaveBeenCalledWith(["side-1"]);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.map((s) => s.id)).toEqual(["files", "side-chat:side-1"]);
    expect(sent.filter((frame) => frame.type === "terminal_close")).toMatchObject([{ terminalId: "t-live" }]);
  });
});

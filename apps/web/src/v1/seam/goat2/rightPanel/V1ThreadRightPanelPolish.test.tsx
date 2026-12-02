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
  type V1ThreadRightPanelProps,
} from "./V1ThreadRightPanel";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";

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

function mountRightPanel(extraProps: Partial<V1ThreadRightPanelProps> = {}) {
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
        <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/stream4" container={row} {...extraProps} />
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

  it("keeps permanent Side N tab labels while showing 40-char auto-summary in archived side-chats drawer and restoring on click", async () => {
    const parent = thread_card__example as unknown as ThreadCard;
    const liveSide = {
      ...parent,
      id: "side-live-1",
      title: "Side 1",
      sideChatOf: parent.id,
      archivedAt: null,
      latestAnswerExcerpt: "Check why retry backoff doubles twice on reconnect when offline",
    } as ThreadCard;
    const archivedSide = {
      ...parent,
      id: "side-arch-2",
      title: "Side 2",
      sideChatOf: parent.id,
      archivedAt: "2026-12-01T10:00:00.000Z",
      latestAnswerExcerpt: "Compare SQLite WAL checkpoint frequency across desktop build profiles",
    } as ThreadCard;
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

    const archiveTrigger = row.querySelector<HTMLButtonElement>("[data-side-chat-archive-trigger]")!;
    expect(archiveTrigger).not.toBeNull();
    expect(archiveTrigger.getAttribute("aria-label")).toBe("Archived side chats (1)");
    await act(async () => {
      archiveTrigger.click();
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

  it("never lists or opens local terminals and disables local workspace actions for remote threads while keeping local threads working", async () => {
    const remoteThreadId = "t-remote-right-panel";
    const localThreadId = "t-local-right-panel";
    const remoteRef = rightPanelThreadRef(remoteThreadId);
    const localRef = rightPanelThreadRef(localThreadId);
    cleanups.push(() => {
      useRightPanelStore.getState().removeThread(remoteRef);
      useRightPanelStore.getState().removeThread(localRef);
    });

    const world = demoWorld();
    const baseThread = world.threads["t-copy"]!;
    world.threads[remoteThreadId] = {
      ...baseThread,
      card: {
        ...baseThread.card,
        id: remoteThreadId,
        engine: { ...baseThread.card.engine, cwd: "/remote/workspace" },
        machine: { nodeId: "peer-build-01", name: "Linux Build Box" },
      },
    };
    world.threads[localThreadId] = {
      ...baseThread,
      card: {
        ...baseThread.card,
        id: localThreadId,
        engine: { ...baseThread.card.engine, cwd: "/local/workspace" },
        machine: null,
      },
    };
    const fake = new FakeHost(world, { connect: "open", now: () => "2026-12-01T00:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null });

    for (let i = 0; i < 40; i += 1) {
      if (
        client.getSnapshot().state.cards[remoteThreadId] &&
        client.getSnapshot().state.cards[localThreadId]
      ) {
        break;
      }
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });
    }
    expect(client.getSnapshot().state.cards[remoteThreadId]?.machine).not.toBeNull();

    // 1. Remote thread: open browser tab so panel mounts, verify zero terminal_list / terminal_open RPCs,
    // and verify Terminal / Files / Changes launcher actions are disabled.
    useRightPanelStore.getState().openBrowser(remoteRef, "remote-browser-tab");
    const remoteRow = document.createElement("div");
    document.body.append(remoteRow);
    const remoteRoot = createRoot(remoteRow);
    cleanups.push(() => {
      act(() => remoteRoot.unmount());
      remoteRow.remove();
    });
    act(() => {
      remoteRoot.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <ToastProvider />
            <V1ThreadRightPanel threadId={remoteThreadId} cwd="/remote/workspace" container={remoteRow} />
          </V1Boundary>
        </HostProvider>,
      );
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30));
    });

    const remoteTerminalFrames = fake.received.filter(
      (f) => f.type === "terminal_list" || f.type === "terminal_open",
    );
    expect(remoteTerminalFrames).toEqual([]);

    const addBtn = remoteRow.querySelector<HTMLButtonElement>('button[aria-label="Add panel surface"]');
    expect(addBtn).not.toBeNull();
    await act(async () => {
      addBtn!.click();
      await Promise.resolve();
    });

    const menuItems = Array.from(document.querySelectorAll<HTMLElement>('[role="menuitem"]'));
    const findItem = (label: string) =>
      menuItems.find((el) => el.textContent?.includes(label));
    const terminalItem = findItem("Terminal");
    const filesItem = findItem("Files");
    const diffItem = findItem("Diff");
    expect(terminalItem).toBeDefined();
    expect(filesItem).toBeDefined();
    expect(diffItem).toBeDefined();
    expect(terminalItem?.getAttribute("aria-disabled")).toBe("true");
    expect(filesItem?.getAttribute("aria-disabled")).toBe("true");
    expect(diffItem?.getAttribute("aria-disabled")).toBe("true");

    // Clicking disabled Terminal item must not open a local terminal.
    await act(async () => {
      terminalItem?.click();
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(
      fake.received.filter((f) => f.type === "terminal_list" || f.type === "terminal_open"),
    ).toEqual([]);

    // Even if a persisted files or diff surface is active on a remote thread, never mount local V1FilesSurface/V1ChangesSurface.
    act(() => {
      useRightPanelStore.getState().open(remoteRef, "files");
    });
    expect(remoteRow.querySelector("[data-mock-files]")).toBeNull();
    expect(remoteRow.querySelector('[data-unavailable-surface="files"]')).not.toBeNull();

    act(() => {
      useRightPanelStore.getState().open(remoteRef, "diff");
    });
    expect(remoteRow.querySelector('[data-right-panel="diff"]')).toBeNull();
    expect(remoteRow.querySelector('[data-unavailable-surface="diff"]')).not.toBeNull();

    // Unmount remote panel before checking local thread.
    act(() => remoteRoot.unmount());

    // 2. Local thread: terminal_list runs and Terminal / Files / Changes launcher actions stay enabled.
    useRightPanelStore.getState().openBrowser(localRef, "local-browser-tab");
    const localRow = document.createElement("div");
    document.body.append(localRow);
    const localRoot = createRoot(localRow);
    cleanups.push(() => {
      act(() => localRoot.unmount());
      localRow.remove();
    });
    act(() => {
      localRoot.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <ToastProvider />
            <V1ThreadRightPanel threadId={localThreadId} cwd="/local/workspace" container={localRow} />
          </V1Boundary>
        </HostProvider>,
      );
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30));
    });

    expect(
      fake.received.some((f) => f.type === "terminal_list" && f.threadId === localThreadId),
    ).toBe(true);

    const localAddBtn = localRow.querySelector<HTMLButtonElement>('button[aria-label="Add panel surface"]');
    expect(localAddBtn).not.toBeNull();
    await act(async () => {
      localAddBtn!.click();
      await Promise.resolve();
    });
    const localMenuItems = Array.from(document.querySelectorAll<HTMLElement>('[role="menuitem"]'));
    const findLocalItem = (label: string) =>
      localMenuItems.find((el) => el.textContent?.includes(label));
    const localTerminalItem = findLocalItem("Terminal");
    expect(localTerminalItem?.getAttribute("aria-disabled")).not.toBe("true");
    expect(findLocalItem("Files")?.getAttribute("aria-disabled")).not.toBe("true");
    expect(findLocalItem("Diff")?.getAttribute("aria-disabled")).not.toBe("true");
    await act(async () => {
      localTerminalItem?.click();
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(
      fake.received.some((f) => f.type === "terminal_open" && f.threadId === localThreadId),
    ).toBe(true);
  });
});

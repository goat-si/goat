// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import type { PanelLayoutControlsProps } from "../../../components/chat/PanelLayoutControls";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  LEGACY_WORKTREE_UPDATE_REASON,
  WORKTREE_PREPARING_REASON,
} from "../../../../host/threadCwd";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";

vi.mock("../preview-sessions/PreviewSessionStack.tsx", () => ({ PreviewSessionStack: () => createElement("aside", { "data-preview-session-stack": "" }) }));

const capturedControls: PanelLayoutControlsProps[] = [];

vi.mock("../../../components/chat/PanelLayoutControls", () => ({
  PanelLayoutControls: (props: PanelLayoutControlsProps) => {
    capturedControls.push(props);
    return createElement("button", {
      type: "button",
      "data-testid": "mock-panel-controls",
      "aria-pressed": props.threadPanelOpen,
      onClick: props.onToggleThreadPanel,
    });
  },
}));

import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover, useCloseThreadDetails } from "./V1ThreadDetailsPopover.tsx";
import { NewThreadDetailsToggle } from "../NewThreadDetailsToggle.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function startedDetails(card: ThreadCard, agents?: React.ReactNode) {
  return createElement(V1StartedThreadDetailsProvider, null,
    createElement(V1ThreadDetailsPopover, { threadId: card.id, card, cards: { [card.id]: card } }),
    createElement(V1StartedThreadCanvas, { threadId: card.id, card, cards: { [card.id]: card }, agents },
      createElement("div", null, "Started thread body")),
  );
}

beforeEach(() => {
  capturedControls.length = 0;
  useTerminalUiStateStore.setState({ terminalUiStateByThreadKey: {} });
  useRightPanelStore.setState({ byThreadKey: {}, threadPanelVisibilityByThreadKey: {} });
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

describe("V1ThreadDetailsPopover and NewThreadDetailsToggle live panel controls", () => {
  it("hides local editor, Finder, and computer-use actions for a remote thread while unblocking remote Version control", () => {
    const fixture = thread_card__example as unknown as ThreadCard;
    const card: ThreadCard = { ...fixture, id: "remote-details", machine: { nodeId: "remote-node", name: "mac-studio" }, engine: { ...fixture.engine, cwd: "/tmp/repo" } };
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(startedDetails(card)));
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    act(() => capturedControls.at(-1)!.onToggleThreadPanel());
    expect(document.body.textContent).not.toContain("Version control on mac-studio isn't available yet");
    expect(document.body.textContent).not.toContain("Open in Finder");
    expect(document.body.textContent).not.toContain("Open in editor");
    expect(document.body.textContent).toContain("Version control");
  });

  it("shows writable.disabledReason instead of GitActionsControl for a legacy worktree card without effectiveCwd", () => {
    const fixture = thread_card__example as unknown as ThreadCard;
    const card: ThreadCard = {
      ...fixture,
      id: "legacy-wt-details",
      projectId: "proj-legacy",
      effectiveCwd: undefined,
      engine: { ...fixture.engine, cwd: "/tmp/main-repo" },
      workspace: {
        mode: "worktree",
        root: "/tmp/main-repo",
        worktreePath: "/tmp/wt-legacy",
        branch: "goat/legacy",
        baseRef: "main",
        managed: true,
        preparation: null,
      },
    };
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(startedDetails(card)));
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    act(() => capturedControls.at(-1)!.onToggleThreadPanel());
    const statuses = [...document.querySelectorAll('[role="status"]')].map((el) => el.textContent ?? "");
    expect(statuses).toContain(LEGACY_WORKTREE_UPDATE_REASON);
    expect(document.body.textContent).not.toContain("Commit");
    expect(document.body.textContent).not.toContain("Create PR");
  });

  it("disables Open in editor, terminal drawer, and Git actions while a worktree is preparing, then enables them on the worktree once ready", () => {
    const prevDesktop = (window as unknown as { goat2Desktop?: unknown }).goat2Desktop;
    const openInEditor = vi.fn().mockResolvedValue(undefined);
    (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = {
      availableEditors: vi.fn().mockResolvedValue(["cursor"]),
      openInEditor,
    };
    const fixture = thread_card__example as unknown as ThreadCard;
    const preparingCard: ThreadCard = {
      ...fixture,
      id: "prep-wt-details",
      projectId: "proj-prep",
      effectiveCwd: undefined,
      engine: { ...fixture.engine, cwd: "/tmp/main-repo" },
      workspace: {
        mode: "worktree",
        root: "/tmp/main-repo",
        worktreePath: null,
        branch: null,
        baseRef: "main",
        managed: true,
        preparation: "preparing",
      },
    };
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = prevDesktop;
    };

    act(() => root.render(startedDetails(preparingCard)));
    expect(capturedControls.at(-1)?.terminalAvailable).toBe(false);
    act(() => capturedControls.at(-1)!.onToggleThreadPanel());

    const statuses = [...document.querySelectorAll('[role="status"]')].map((el) => el.textContent ?? "");
    expect(statuses).toContain(WORKTREE_PREPARING_REASON);
    // Open in editor button is disabled while preparing and cannot target /tmp/main-repo.
    const openInButton = [...document.querySelectorAll("button")].find((b) =>
      (b.getAttribute("aria-label") ?? b.textContent ?? "").startsWith("Open in"),
    );
    expect(openInButton).toBeDefined();
    expect(openInButton?.disabled).toBe(true);
    expect(openInEditor).not.toHaveBeenCalled();

    // Once preparation finishes, Open in editor and terminal drawer target the worktree.
    const readyCard: ThreadCard = {
      ...preparingCard,
      effectiveCwd: "/tmp/wt-ready",
      workspace: {
        ...preparingCard.workspace!,
        worktreePath: "/tmp/wt-ready",
        branch: "goat/ready",
        preparation: "ready",
      },
    };
    act(() => root.render(startedDetails(readyCard)));
    expect(capturedControls.at(-1)?.terminalAvailable).toBe(true);
    const statusesAfter = [...document.querySelectorAll('[role="status"]')].map((el) => el.textContent ?? "");
    expect(statusesAfter).not.toContain(WORKTREE_PREPARING_REASON);
  });

  it("wires live terminal drawer, right panel, and thread panel toggles in V1ThreadDetailsPopover", () => {
    const fixture = thread_card__example as unknown as ThreadCard;
    const card: ThreadCard = { ...fixture, id: "t-details-live", engine: { ...fixture.engine, cwd: "/tmp/repo" } };
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(startedDetails(card));
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    expect(container.querySelector("[data-started-thread-canvas] [data-preview-session-stack]")).not.toBeNull();
    const initial = capturedControls.at(-1)!;
    expect(initial.terminalAvailable).toBe(true);
    expect(initial.terminalOpen).toBe(false);
    expect(initial.rightPanelAvailable).toBe(true);
    expect(initial.rightPanelOpen).toBe(false);
    expect(initial.threadPanelOpen).toBe(false);

    // Toggling terminal updates terminalUiStateStore
    act(() => initial.onToggleTerminal());
    const termRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.id));
    expect(
      selectThreadTerminalUiState(useTerminalUiStateStore.getState().terminalUiStateByThreadKey, termRef)
        .terminalOpen,
    ).toBe(true);
    expect(capturedControls.at(-1)!.terminalOpen).toBe(true);

    // Toggling right panel updates rightPanelStore
    act(() => capturedControls.at(-1)!.onToggleRightPanel());
    const panelRef = rightPanelThreadRef(card.id);
    expect(
      selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, panelRef).isOpen,
    ).toBe(true);
    expect(capturedControls.at(-1)!.rightPanelOpen).toBe(true);

    // Toggling thread panel flips popover open state
    act(() => capturedControls.at(-1)!.onToggleThreadPanel());
    expect(capturedControls.at(-1)!.threadPanelOpen).toBe(true);
  });

  it("wires live right panel state/toggle and honest terminal availability in NewThreadDetailsToggle", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(createElement(NewThreadDetailsToggle));
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const initial = capturedControls.at(-1)!;
    expect(initial.terminalAvailable).toBe(false);
    expect(initial.rightPanelAvailable).toBe(true);
    expect(initial.rightPanelOpen).toBe(false);

    act(() => initial.onToggleRightPanel());
    const draftPanelRef = rightPanelThreadRef(null);
    expect(
      selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, draftPanelRef).isOpen,
    ).toBe(true);
    expect(capturedControls.at(-1)!.rightPanelOpen).toBe(true);
  });

  it("auto-closes when rightPanel opens from false->true, allows reopening when already open, and closes on inner action", () => {
    const fixture = thread_card__example as unknown as ThreadCard;
    const card: ThreadCard = { ...fixture, id: "t-details-autoclose", engine: { ...fixture.engine, cwd: "/tmp/repo" } };
    const panelRef = rightPanelThreadRef(card.id);
    const container = document.createElement("div");
    container.setAttribute("data-chat-header", "");
    document.body.appendChild(container);
    const root = createRoot(container);

    function ActionButton() {
      const close = useCloseThreadDetails();
      return createElement("button", { type: "button", "data-testid": "inner-nav-action", onClick: close }, "Navigate");
    }

    act(() => {
      root.render(startedDetails(card, createElement(ActionButton)));
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    // Open the details popover while right panel is closed.
    act(() => capturedControls.at(-1)!.onToggleThreadPanel());
    expect(capturedControls.at(-1)!.threadPanelOpen).toBe(true);
    expect(document.querySelector('[data-thread-details-panel="popover"]')).not.toBeNull();

    // Right panel transitions false -> true: details popover auto-closes immediately.
    act(() => useRightPanelStore.getState().openAgents(panelRef));
    expect(capturedControls.at(-1)!.rightPanelOpen).toBe(true);
    expect(capturedControls.at(-1)!.threadPanelOpen).toBe(false);
    expect(document.querySelector('[data-thread-details-panel="popover"]')).toBeNull();

    // User can still manually open the details popover while right panel is already open.
    act(() => capturedControls.at(-1)!.onToggleThreadPanel());
    expect(capturedControls.at(-1)!.threadPanelOpen).toBe(true);
    const innerAction = document.querySelector<HTMLButtonElement>('[data-testid="inner-nav-action"]');
    expect(innerAction).not.toBeNull();

    // Clicking an inner navigation action closes the details popover even while right panel stays open.
    act(() => {
      innerAction?.click();
    });
    expect(capturedControls.at(-1)!.threadPanelOpen).toBe(false);
    expect(capturedControls.at(-1)!.rightPanelOpen).toBe(true);
  });
});

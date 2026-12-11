// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { effectiveThreadCwd, WORKTREE_PREPARING_REASON } from "../host/threadCwd.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { V1I18n } from "../i18n.tsx";

const renderedFilesCwds: string[] = [];

vi.mock("../files/V1FilesSurface.tsx", () => ({
  V1FilesSurface: (props: { readonly cwd: string }) => {
    renderedFilesCwds.push(props.cwd);
    return createElement("div", { "data-mock-files-surface": props.cwd }, `Files:${props.cwd}`);
  },
}));

import { V1ThreadRightPanel, rightPanelThreadRef } from "./V1ThreadRightPanel.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

describe("V1ThreadRightPanel preparing worktree guard", () => {
  let cleanup: (() => void) | null = null;

  beforeEach(() => {
    renderedFilesCwds.length = 0;
    useRightPanelStore.setState({ byThreadKey: {}, threadPanelVisibilityByThreadKey: {} });
  });

  afterEach(() => {
    cleanup?.();
    cleanup = null;
    document.body.innerHTML = "";
  });

  it("blocks Files tab open/save with the preparing state while a worktree prepares, then mounts Files on the worktree once ready", () => {
    const { effectiveCwd: _omitted, ...fixtureBase } = thread_card__example as unknown as ThreadCard;
    const threadId = "t-prep-panel";
    const preparingCard: ThreadCard = {
      ...fixtureBase,
      id: threadId,
      projectId: "proj-1",
      engine: { ...fixtureBase.engine, cwd: "/tmp/main-checkout" },
      workspace: {
        mode: "worktree",
        root: "/tmp/main-checkout",
        worktreePath: null,
        branch: null,
        baseRef: "main",
        managed: true,
        preparation: "preparing",
      },
    };
    const listeners = new Set<() => void>();
    const terminalsSnapshot = { summaries: [], caughtUp: true };
    let snapshot = {
      connection: "open",
      state: { cards: { [threadId]: preparingCard }, threads: {}, bots: {}, toolOutput: {} },
      outbox: [],
    };
    const workspaceWriteFile = vi.fn();
    const client = {
      subscribe: (listener: () => void) => {
        listeners.add(listener);
        return () => {
          listeners.delete(listener);
        };
      },
      getSnapshot: () => snapshot,
      setDocumentHidden: () => {},
      watchHostStatus: () => () => {},
      getHostStatus: () => null,
      watchForgeCapability: () => () => {},
      getForgeCapability: () => false,
      watchTerminals: () => () => {},
      getTerminals: () => terminalsSnapshot,
      watchTerminalEvents: () => () => {},
      terminalList: () => Promise.resolve({ type: "command_result", reqId: "1", ok: true, terminals: [] }),
      workspaceWriteFile,
    } as unknown as HostClient;

    const ref = rightPanelThreadRef(threadId);
    useRightPanelStore.getState().open(ref, "files");

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const renderPanel = (card: ThreadCard) => {
      snapshot = {
        ...snapshot,
        state: { ...snapshot.state, cards: { [threadId]: card } },
      };
      act(() => {
        for (const listener of listeners) listener();
        root.render(
          createElement(
            V1I18n,
            null,
            createElement(
              HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
              { value: { client, now: () => new Date(), desktop: false, build: null } },
              createElement(V1ThreadRightPanel, {
                threadId,
                cwd: effectiveThreadCwd(card),
                container: null,
              }),
            ),
          ),
        );
      });
    };

    // During preparation: effectiveThreadCwd is null, Files surface does NOT mount, preparing notice is shown.
    renderPanel(preparingCard);
    expect(effectiveThreadCwd(preparingCard)).toBeNull();
    expect(renderedFilesCwds).toEqual([]);
    expect(workspaceWriteFile).not.toHaveBeenCalled();
    const filesNotice = container.querySelector('[data-worktree-not-ready="files"]');
    expect(filesNotice?.textContent).toBe(WORKTREE_PREPARING_REASON);

    // Diff and Terminal tabs also show the preparing notice instead of acting on the main checkout.
    act(() => {
      useRightPanelStore.getState().open(ref, "diff");
    });
    expect(container.querySelector('[data-worktree-not-ready="diff"]')?.textContent).toBe(
      WORKTREE_PREPARING_REASON,
    );
    act(() => {
      useRightPanelStore.getState().openTerminal(ref, "default");
    });
    expect(container.querySelector('[data-worktree-not-ready="terminal"]')?.textContent).toBe(
      WORKTREE_PREPARING_REASON,
    );
    act(() => {
      useRightPanelStore.getState().open(ref, "files");
    });
    expect(renderedFilesCwds).toEqual([]);

    // After preparation completes: effectiveThreadCwd is the worktree path, Files surface mounts on /tmp/wt-ready.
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
    renderPanel(readyCard);
    expect(effectiveThreadCwd(readyCard)).toBe("/tmp/wt-ready");
    expect(container.querySelector("[data-worktree-not-ready]")).toBeNull();
    expect(container.querySelector('[data-mock-files-surface="/tmp/wt-ready"]')).not.toBeNull();
    expect(Array.from(new Set(renderedFilesCwds))).toEqual(["/tmp/wt-ready"]);
  });
});

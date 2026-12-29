// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { V1I18n } from "../../i18n.tsx";
import { clearThreadSidebarSearch } from "../../sidebar/ThreadSidebarHeader.tsx";
import { ThreadSidebarList, type ThreadSidebarListProps } from "../../sidebar/ThreadSidebarList.tsx";
import { type Goat2SidebarCard } from "../../sidebar/cardShell.ts";
import { setSidebarRowLayout } from "../../sidebar/sidebarRowLayout.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(
  id: string,
  title: string,
  overrides: Partial<Goat2SidebarCard> = {},
): Goat2SidebarCard {
  const baseTime = "2026-12-03T10:00:00.000Z";
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/Users/dev/goat2",
    },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    archivedAt: null,
    updatedAt: baseTime,
    ...overrides,
  } as Goat2SidebarCard;
}

let cleanup: (() => void) | null = null;

function installJsdomMocks() {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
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
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  Element.prototype.getAnimations = () => [];
  Element.prototype.scrollIntoView = () => {};
}

function mountSidebar(
  cards: Record<string, Goat2SidebarCard>,
  activeThreadId: string | null = null,
  providers: ThreadSidebarListProps["providers"] = null,
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  const noop = () => {};
  const client = new HostClient(new OfflineTransport(), {
    outbox: memoryStorage(),
    cache: null,
    demo: null,
  });
  const props: ThreadSidebarListProps = {
    cards,
    activeThreadId,
    foldOpen: true,
    onFoldOpenChange: noop,
    snoozedOpen: false,
    onSnoozedOpenChange: noop,
    onOpenThread: noop,
    onPin: noop,
    onUnpin: noop,
    onReorderPinned: async () => true,
    onRename: noop,
    onSettle: noop,
    onUnsettle: noop,
    onSnooze: noop,
    onUnsnooze: noop,
    onSetAutoSettle: noop,
    onArchive: noop,
    onRegenerateTitle: noop,
    onDelete: noop,
    onError: noop,
    onMarkThreadsRead: async () => new Set<string>(),
    providers,
  } as ThreadSidebarListProps;

  act(() => {
    root.render(
      createElement(
        V1I18n,
        null,
        createElement(
          HostProvider as import("react").ComponentType<
            Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & {
              children?: import("react").ReactNode;
            }
          >,
          { value: { client, now: () => new Date(), desktop: false, build: null } },
          createElement(ThreadSidebarList, props),
        ),
      ),
    );
  });

  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
    cleanup = null;
  };
  return container;
}

describe("Phase 05 SidebarThreadRow keycap and INV-08 4-state separation", () => {
  beforeEach(() => {
    installJsdomMocks();
    window.localStorage.clear();
    clearThreadSidebarSearch();
    setSidebarRowLayout("two-line");
  });

  afterEach(() => {
    cleanup?.();
    vi.restoreAllMocks();
    window.localStorage.clear();
  });

  it("assigns distinct data-row-status values across needs-you, running, unread, and done, with one dot per meaning", () => {
    const cards: Record<string, Goat2SidebarCard> = {
      "t-needs": makeCard("t-needs", "Approve migration", {
        status: "needs_you",
        needsYou: { kind: "approval", summary: "Run command" },
      } as Partial<Goat2SidebarCard>),
      "t-running": makeCard("t-running", "Build release bundle", {
        status: "running",
      } as Partial<Goat2SidebarCard>),
      "t-unread": makeCard("t-unread", "Finished report", {
        status: "idle",
        unread: true,
        latestAnswerExcerpt: "Done",
        latestRunOutcome: "completed",
      } as Partial<Goat2SidebarCard>),
      "t-done": makeCard("t-done", "Settled refactor", {
        status: "idle",
        unread: false,
        latestAnswerExcerpt: "Merged",
        latestRunOutcome: "completed",
      } as Partial<Goat2SidebarCard>),
      "t-blank": makeCard("t-blank", "Fresh empty thread", {
        status: "idle",
        unread: false,
        latestAnswerExcerpt: "",
      } as Partial<Goat2SidebarCard>),
      "t-seen-failed": makeCard("t-seen-failed", "Seen failed run", {
        status: "failed",
        unread: false,
        latestRunOutcome: "failed",
      } as Partial<Goat2SidebarCard>),
      "t-unread-failed": makeCard("t-unread-failed", "Unread failed run", {
        status: "failed",
        unread: true,
        latestRunOutcome: "failed",
      } as Partial<Goat2SidebarCard>),
      "t-interrupted": makeCard("t-interrupted", "Interrupted with excerpt", {
        status: "idle",
        unread: false,
        latestAnswerExcerpt: "Partial answer before stop",
        latestRunOutcome: "interrupted",
      } as Partial<Goat2SidebarCard>),
      "t-completed-empty": makeCard("t-completed-empty", "Completed empty excerpt", {
        status: "idle",
        unread: false,
        latestAnswerExcerpt: "",
        latestRunOutcome: "completed",
      } as Partial<Goat2SidebarCard>),
    };

    const container = mountSidebar(cards, "t-running");

    const needsRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-needs"]')!;
    const runRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-running"]')!;
    const unreadRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-unread"]')!;
    const doneRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-done"]')!;
    const blankRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-blank"]')!;
    const seenFailedRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-seen-failed"]')!;
    const unreadFailedRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-unread-failed"]')!;
    const interruptedRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-interrupted"]')!;
    const completedEmptyRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-completed-empty"]')!;

    // 1. Needs you: 6px filled accent dot outside the hover-hidden status container.
    expect(needsRow.getAttribute("data-row-status")).toBe("needs-you");
    const needsDot = needsRow.querySelector<HTMLElement>('[data-row-status-dot="needs-you"]');
    expect(needsDot).not.toBeNull();
    expect(needsDot?.className).toContain("bg-(--signal-needs)");
    expect(needsDot?.closest(".group-any-hover\\/sidebar-row\\:hidden")).toBeNull();

    // 2. Running: neutral stepped ring, a 400 title without any row opacity, and a single-rim active row (no double
    // light:ring-1 or light:shadow-xs).
    expect(runRow.getAttribute("data-row-status")).toBe("running");
    expect(runRow.getAttribute("aria-current")).toBe("page");
    expect(runRow.querySelector("[data-sidebar-spinner]")).not.toBeNull();
    expect(runRow.className).toContain("rounded-(--radius-row)");
    expect(runRow.querySelector("span[dir]")?.className).toContain("font-normal");
    expect(runRow.className).not.toMatch(/\bopacity-/);
    expect(runRow.className).not.toContain("light:ring-1");
    expect(runRow.className).not.toContain("light:shadow-xs");

    // 3. Unread: the status slot carries the --signal-unread dot (sidebar.css; every title is 600), zero done check icon.
    expect(unreadRow.getAttribute("data-row-status")).toBe("unread");
    expect(unreadRow.querySelector("span[dir]")?.className).toContain("font-semibold");
    expect(unreadRow.querySelector("[data-sidebar-status-slot]")).not.toBeNull();
    expect(unreadRow.querySelector(".bg-info")).toBeNull();
    expect(unreadRow.querySelector('[data-row-status-icon="done"]')).toBeNull();

    // 4. Done: idle/stopped completed row stays clean without a checkmark icon or bg-info dot.
    expect(doneRow.getAttribute("data-row-status")).toBe("done");
    expect(doneRow.querySelector("span[dir]")?.className).toContain("font-semibold");
    expect(doneRow.querySelector('[data-row-status-icon="done"]')).toBeNull();
    expect(doneRow.querySelector(".bg-info")).toBeNull();

    // 5. Blank, seen-failed, and interrupted-with-excerpt rows must NOT be falsely marked "done".
    expect(blankRow.getAttribute("data-row-status")).toBeNull();
    expect(blankRow.querySelector('[data-row-status-icon="done"]')).toBeNull();
    expect(blankRow.querySelector(".bg-info")).toBeNull();
    expect(seenFailedRow.getAttribute("data-row-status")).toBeNull();
    expect(seenFailedRow.querySelector('[data-row-status-icon="done"]')).toBeNull();
    expect(interruptedRow.getAttribute("data-row-status")).toBeNull();
    expect(interruptedRow.querySelector('[data-row-status-icon="done"]')).toBeNull();

    // 6. Explicit latestRunOutcome="completed" still gets data-row-status="done" without rendering a checkmark icon.
    expect(completedEmptyRow.getAttribute("data-row-status")).toBe("done");
    expect(completedEmptyRow.querySelector('[data-row-status-icon="done"]')).toBeNull();

    // 7. Unread failed row gets "failed" status with neutral ink (never red or "done").
    expect(unreadFailedRow.getAttribute("data-row-status")).toBe("failed");
    expect(unreadFailedRow.querySelector('[data-row-status-icon="done"]')).toBeNull();
  });

  it("keeps the needs-you dot working and omits done checkmarks in one-line (slim) layout", () => {
    setSidebarRowLayout("one-line");
    const container = mountSidebar({
      "t-needs-slim": makeCard("t-needs-slim", "Approve slim", {
        status: "needs_you",
        needsYou: { kind: "question", summary: "Pick one" },
      } as Partial<Goat2SidebarCard>),
      "t-done-slim": makeCard("t-done-slim", "Done slim", {
        status: "idle",
        unread: false,
        latestAnswerExcerpt: "Completed",
        latestRunOutcome: "completed",
      } as Partial<Goat2SidebarCard>),
    });

    const needsSlim = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-needs-slim"]')!;
    expect(needsSlim.getAttribute("data-testid")).toBe("sidebar-row-slim");
    expect(needsSlim.getAttribute("data-row-status")).toBe("needs-you");
    const dot = needsSlim.querySelector<HTMLElement>('[data-row-status-dot="needs-you"]');
    expect(dot).not.toBeNull();
    expect(dot?.closest(".group-any-hover\\/sidebar-row\\:opacity-0")).toBeNull();

    const doneSlim = container.querySelector<HTMLElement>('[data-sidebar-row$=":t-done-slim"]')!;
    expect(doneSlim.getAttribute("data-testid")).toBe("sidebar-row-slim");
    expect(doneSlim.getAttribute("data-row-status")).toBe("done");
    expect(doneSlim.querySelector('[data-row-status-icon="done"]')).toBeNull();
  });

  it("removes drag ghost gradients in SidebarThreadRow and hides the settled header hairline in sidebar.css", () => {
    const rowSrc = fs.readFileSync(path.join(import.meta.dirname, "SidebarThreadRow.tsx"), "utf8");
    expect(rowSrc).not.toContain("bg-linear-to-b");
    expect(rowSrc).not.toContain("light:ring-1");
    expect(rowSrc).not.toContain("bg-info");

    const sidebarCss = fs.readFileSync(
      path.resolve(import.meta.dirname, "../../sidebar/sidebar.css"),
      "utf8",
    );
    expect(sidebarCss).toContain('[data-testid="sidebar-settled-header"] button > span[aria-hidden].h-px');
    expect(sidebarCss).toContain("visibility: hidden;");
    // One selected row in every list: a fill, no white keycap (DESIGN.md §2.3).
    expect(sidebarCss).toMatch(/\[aria-current="page"\] \{\s*background-color: var\(--surface-row-selected\);\s*\}/);
    expect(sidebarCss).not.toContain("--surface-row-active");
    expect(sidebarCss).toContain("border-radius: var(--radius-row);");
    expect(sidebarCss).toContain("background-color: var(--signal-unread);");
  });

  it("renders provider icons for remote threads with numbered accounts (antigravity-3, codex-2, claude-2) not in local catalog", () => {
    const localProviders: NonNullable<ThreadSidebarListProps["providers"]> = [
      { instanceId: "antigravity", driver: "antigravity", displayName: "Antigravity", enabled: true },
      { instanceId: "codex", driver: "codex", displayName: "Codex", enabled: true },
    ];
    const remoteMachine = { nodeId: "lidge-node", name: "lidge" };
    const cards: Record<string, Goat2SidebarCard> = {
      "local-ag": makeCard("local-ag", "Local Antigravity", {
        engine: {
          providerInstanceId: "antigravity",
          modelSelection: { instanceId: "antigravity", model: "gemini-4-neon" },
          runtimeMode: "full-access",
          cwd: "/Users/dev/goat2",
        },
      }),
      "lidge-node:remote-ag-3": makeCard("remote-ag-3", "DEEP-PERF-6", {
        machine: remoteMachine,
        status: "running",
        engine: {
          providerInstanceId: "antigravity-3",
          modelSelection: { instanceId: "antigravity-3", model: "gemini-4-neon" },
          runtimeMode: "full-access",
          cwd: "/home/dev/goat2",
        },
      }),
      "lidge-node:remote-ag-2": makeCard("remote-ag-2", "DEEP-PERF-5", {
        machine: remoteMachine,
        status: "running",
        engine: {
          providerInstanceId: "antigravity-2",
          modelSelection: { instanceId: "antigravity-2", model: "gemini-4-carbon" },
          runtimeMode: "full-access",
          cwd: "/home/dev/goat2",
        },
      }),
      "lidge-node:remote-codex-2": makeCard("remote-codex-2", "Remote Codex 2", {
        machine: remoteMachine,
        engine: {
          providerInstanceId: "codex-2",
          modelSelection: { instanceId: "codex-2", model: "gpt-6.1-sol" },
          runtimeMode: "full-access",
          cwd: "/home/dev/goat2",
        },
      }),
      "lidge-node:remote-claude-2": makeCard("remote-claude-2", "Remote Claude 2", {
        machine: remoteMachine,
        engine: {
          providerInstanceId: "claude-2",
          modelSelection: { instanceId: "claude-2", model: "claude-opus-5-5" },
          runtimeMode: "full-access",
          cwd: "/home/dev/goat2",
        },
      }),
      "lidge-node:remote-custom-ag": makeCard("remote-custom-ag", "Remote Custom Antigravity", {
        machine: remoteMachine,
        engine: {
          providerInstanceId: "work-remote",
          modelSelection: { instanceId: "work-remote", model: "gemini-4-neon" },
          runtimeMode: "full-access",
          cwd: "/home/dev/goat2",
        },
      }),
    };

    const container = mountSidebar(cards, null, localProviders);
    const localRow = container.querySelector<HTMLElement>('[data-sidebar-row$=":local-ag"]')!;
    const localSvgPath = localRow.querySelector('[role="img"] svg path')?.getAttribute("d");
    expect(localSvgPath).toBeTruthy();

    for (const [id, expectedLabel] of [
      ["remote-ag-3", "Antigravity 3"],
      ["remote-ag-2", "Antigravity 2"],
      ["remote-codex-2", "Codex 2"],
      ["remote-claude-2", "Claude 2"],
      ["remote-custom-ag", "Work Remote"],
    ] as const) {
      const row = container.querySelector<HTMLElement>(`[data-sidebar-row$=":${id}"]`)!;
      expect(row, id).not.toBeNull();
      const img = row.querySelector<HTMLElement>('[role="img"]');
      expect(img, `provider icon missing on ${id}`).not.toBeNull();
      expect(img?.getAttribute("aria-label"), id).toBe(expectedLabel);
      expect(img?.querySelector("svg"), `svg missing on ${id}`).not.toBeNull();
      if (id.includes("ag")) {
        expect(img?.querySelector("svg path")?.getAttribute("d"), id).toBe(localSvgPath);
      }
    }
  });
});

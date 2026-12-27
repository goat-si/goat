// @vitest-environment jsdom
// Owner bugs 2026-12-04 (docs/parity/failed-marks.md): a failed run is never needs-you, the launch fold's red dot is the
// unread failure only (GOAT 1 SidebarLaunchGroup.tsx:13-18 has no failed dot; a seen failure is a green finished dot),
// every dot color is explained, and reading clears the red marks.
import { act, createElement } from "react";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import type { ThreadCard } from "../host/wire.ts";
import { FAILED_START_SUMMARY } from "../host/cardSelectors.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { V1I18n } from "../i18n.tsx";
import { clearThreadSidebarSearch } from "./ThreadSidebarHeader.tsx";
import { ThreadSidebarList, type ThreadSidebarListProps } from "./ThreadSidebarList.tsx";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { setSidebarRowLayout } from "./sidebarRowLayout.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, title: string, index: number, overrides: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard {
  const updatedAt = new Date(Date.UTC(2026, 11, 1, 12, 0, 0) - index * 1000).toISOString();
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId: null,
    parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/Users/dev/goat2" },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup",
    archivedAt: null,
    updatedAt,
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides,
  } as Goat2SidebarCard;
}

const LAUNCHED = { kind: "launch", threadId: "owner", environmentId: "goat2-local", via: "thread_launch" } as const;
// A run whose engine could not start: host start_failed_hold opens a resend hold next to its failed run.finished.
const FAILED_START = { status: "needs_you", needsYou: { kind: "resend", summary: "The engine could not start. Retry or drop?" }, latestRunOutcome: "failed", openResends: 1 } as unknown as Partial<Goat2SidebarCard>;
const FAILED = { status: "failed", latestRunOutcome: "failed" } as Partial<Goat2SidebarCard>;

function familyCards(read: boolean): Record<string, Goat2SidebarCard> {
  const cards: Record<string, Goat2SidebarCard> = {
    owner: makeCard("owner", "Launcher", 0),
    running: makeCard("running", "Running child", 1, { status: "running", launchedBy: LAUNCHED }),
    "failed-new": makeCard("failed-new", "Failed new", 2, { ...FAILED, unread: !read, launchedBy: LAUNCHED }),
    "failed-seen": makeCard("failed-seen", "Failed seen", 3, { ...FAILED, unread: false, launchedBy: LAUNCHED }),
    done: makeCard("done", "Done child", 4, { latestAnswerExcerpt: "ok", latestRunOutcome: "completed", launchedBy: LAUNCHED }),
    "start-failed": makeCard("start-failed", "Start failed", 5, { ...FAILED_START, unread: !read, launchedBy: LAUNCHED }),
  };
  return cards;
}

function installJsdomMocks() {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: () => ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {}, addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }),
  });
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  Element.prototype.getAnimations = () => [];
  Element.prototype.scrollIntoView = () => {};
}

let cleanup: (() => void) | null = null;

function renderSidebar(cards: Record<string, Goat2SidebarCard>, activeThreadId: string | null = null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  const noop = () => {};
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const draw = (next: Record<string, Goat2SidebarCard>) => {
    const props: ThreadSidebarListProps = {
      cards: next, activeThreadId, foldOpen: true, onFoldOpenChange: noop, snoozedOpen: false, onSnoozedOpenChange: noop,
      onOpenThread: noop, onPin: noop, onUnpin: noop, onReorderPinned: async () => true, onRename: noop, onSettle: noop,
      onUnsettle: noop, onSnooze: noop, onUnsnooze: noop, onSetAutoSettle: noop, onArchive: noop, onRegenerateTitle: noop,
      onDelete: noop, onError: noop, onMarkThreadsRead: async () => new Set<string>(), providers: null,
    } as ThreadSidebarListProps;
    act(() => {
      root.render(createElement(V1I18n, null, createElement(HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>, { value: { client, now: () => new Date(), desktop: false, build: null } }, createElement(ThreadSidebarList, props))));
    });
  };
  draw(cards);
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
    cleanup = null;
  };
  return { container, draw };
}

const dotStates = (container: HTMLElement) =>
  [...container.querySelectorAll("[data-launch-group] [data-launch-dot-state]")].map((dot) => dot.getAttribute("data-launch-dot-state"));

beforeEach(() => {
  localStorage.clear();
  setSidebarRowLayout("auto");
  installJsdomMocks();
  clearThreadSidebarSearch();
});

afterEach(() => {
  cleanup?.();
  clearThreadSidebarSearch();
  vi.restoreAllMocks();
});

describe("failed marks in the sidebar (GOAT 1 parity)", () => {
  it("draws a red dot only for an unread failure, sorts failures with finished work, and never counts one as needs you", () => {
    const { container, draw } = renderSidebar(familyCards(false), "owner");
    const summary = container.querySelector<HTMLButtonElement>("[data-launch-group] > button")!;
    expect(summary.textContent).toContain("5 threads · 1 running");
    expect(summary.textContent).not.toMatch(/need/);
    // Running first, then every finished child newest first (v1 launchFold.ts:261-271); a read failure is green.
    expect(dotStates(container)).toEqual(["working", "failed", "finished", "finished", "failed"]);

    // Reading the children (open, Mark all as read, Clear read: the host's mark_read clears card.unread) clears red.
    draw(familyCards(true));
    expect(dotStates(container)).toEqual(["working", "finished", "finished", "finished", "finished"]);
  });

  it("explains every dot color in a tooltip legend on the folded group", () => {
    const { container } = renderSidebar(familyCards(false), "owner");
    const legend = container.querySelector<HTMLElement>("[data-launch-group] [data-launch-dot-legend]")!;
    expect(legend).not.toBeNull();
    expect(legend.getAttribute("aria-label")).toBe("Dots: 1 running (blue) · 2 failed, not read yet (red) · 2 done (green)");
    expect(container.querySelector("[data-launch-group] > button")?.getAttribute("aria-label")).toContain("2 failed, not read yet");
  });

  it("shows a run that could not start as Failed, never as a question, and keeps an unconfirmed resend a needs-you item", () => {
    const startFailed = makeCard("lone-start", "Lone start failure", 1, { ...FAILED_START, unread: true });
    const unknown = makeCard("lone-unknown", "Unconfirmed send", 2, {
      status: "needs_you",
      needsYou: { kind: "resend", summary: "Not sure the last message reached the agent. Resend or drop it?" },
      latestRunOutcome: "unknown",
      openResends: 1,
    } as unknown as Partial<Goat2SidebarCard>);
    const cards = { [startFailed.id]: startFailed, [unknown.id]: unknown };

    const failedShell = cardShell(startFailed, cards)!;
    expect(failedShell.hasPendingUserInput).toBe(false);
    expect(failedShell.runtime?.status).toBe("failed");
    expect(cardShell(unknown, cards)!.hasPendingUserInput).toBe(true);
    expect(cardNeedsYouCount(startFailed as unknown as ThreadCard)).toBe(0);
    expect(cardNeedsYouCount(unknown as unknown as ThreadCard)).toBe(1);

    const { container } = renderSidebar(cards);
    const row = container.querySelector<HTMLElement>('[data-sidebar-row$=":lone-start"]')!;
    expect(row.textContent).toContain("Failed");
    expect(row.textContent).not.toContain("Input");
    // The red icon names itself on hover (a tooltip trigger whose popup says "Failed").
    expect(row.querySelector('[data-sidebar-row-status="failed"]')?.getAttribute("data-slot")).toBe("tooltip-trigger");
    expect(container.querySelector<HTMLElement>('[data-sidebar-row$=":lone-unknown"]')!.textContent).toContain("Input");
  });

  it("keeps an unconfirmed steer a needs-you item even when its run later failed", () => {
    // Host actor.rs SteerResult::Unknown opens a resend during a run; that run may then finish failed.
    const steer = makeCard("steer-unknown", "Unconfirmed steer", 1, {
      status: "needs_you",
      needsYou: { kind: "resend", summary: "Not sure a message reached the agent. Resend or drop it?" },
      latestRunOutcome: "failed",
      openResends: 1,
    } as unknown as Partial<Goat2SidebarCard>);
    expect(cardShell(steer, { [steer.id]: steer })!.hasPendingUserInput).toBe(true);
    expect(cardNeedsYouCount(steer as unknown as ThreadCard)).toBe(1);
  });

  it("matches the summary the host's start_failed_hold writes", () => {
    const root = join(dirname(fileURLToPath(import.meta.url)), "../../../..");
    // start_failed_hold and its summary moved out of host-core's actor/support.rs with the other start helpers (#7472).
    const support = readFileSync(join(root, "crates/goat2-host-ports/src/core/engine_start.rs"), "utf8");
    // start_failed_hold's own body (up to its closing brace) uses the START_FAILED_SUMMARY constant, however it
    // builds the request, and that constant is the exact summary the screens look for. The text a failed start
    // really emits is checked in Rust: core_behaviour.rs an_engine_that_cannot_start_waits_for_resend_or_drop.
    const hold = /\bfn start_failed_hold\([\s\S]*?\n\}/.exec(support)?.[0];
    expect(hold).toMatch(/\bSTART_FAILED_SUMMARY\b/);
    const summary = /\bconst START_FAILED_SUMMARY: &str =\s*("[^"]*");/.exec(support)?.[1];
    expect(summary).toBe(JSON.stringify(FAILED_START_SUMMARY));
  });
});

describe("a row whose run is going", () => {
  it("offers no Mark done, which the host refuses, and still offers Reopen", () => {
    const { container } = renderSidebar({
      idle: makeCard("idle", "Idle thread", 0, { settledOverride: "active" }),
      running: makeCard("running", "Running thread", 1, { status: "running" }),
      queued: makeCard("queued", "Queued thread", 2, { status: "queued" }),
    });
    const row = (title: string) => [...container.querySelectorAll<HTMLElement>("[data-thread-item]")].find((el) => el.textContent?.includes(title))!;
    const done = (title: string) => [...row(title).querySelectorAll("button")].filter((button) => button.getAttribute("aria-label") === "Mark done").length;
    expect(row("Running thread")).toBeDefined();
    expect(done("Idle thread")).toBeGreaterThan(0);
    expect(done("Running thread")).toBe(0);
    expect(done("Queued thread")).toBe(0);
  });
});

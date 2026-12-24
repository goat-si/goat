// @vitest-environment jsdom
// Lane goat2_ts_p6_i18n_sweep (PRD part6 #4): the thread view, its sidebar and the agents and lineage surfaces show
// the active language, not English written into the component. Each check reads the expected text from the language's
// catalog by key, so it fails while the key (or the component's use of it) is missing.
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";
import { V1I18n } from "./i18n.tsx";
import { AgentRunningChip } from "./agents/AgentRunningChip.tsx";
import { AgentsSurface } from "./agents/AgentsSurface.tsx";
import type { AgentProjection } from "./agents/model.ts";
import { TimelineReplaySkeleton } from "./threads/settledLines.tsx";
import { ScrollToEndButton } from "./timeline/TimelineOverlays.tsx";
import { TurnForkMenu } from "./timeline/TurnForkMenu.tsx";
import { RailMorePopover } from "./sidebar/RailMorePopover.tsx";
import { launchDotLegend } from "./sidebar/Goat2SidebarLaunchGroup.tsx";
import { WorkingTimelineRow } from "./components/chat/TimelineWorkGroupRows.tsx";
import { formatWorkLogDuration } from "./components/chat/TimelineWorkEntryRow.logic.ts";
import { TurnFoldLabel } from "./components/chat/TurnFoldLabel.tsx";
import { SubagentElapsed } from "./components/chat/V2LifecycleRow.tsx";
import { TimelineRowActivityCtx, TimelineRowCtx } from "./components/chat/timelineRowContext.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("@legendapp/list/react", () => ({ LegendList: () => null }));

type Catalog = Readonly<Record<string, string>>;
const WEB_CATALOGS = import.meta.glob<{ readonly default: Catalog }>("./i18n/translations/*.ts", { eager: true });
const catalogs = new Map<string, Catalog>();
function catalog(locale: string): Catalog {
  let found = catalogs.get(locale);
  if (!found) {
    found = WEB_CATALOGS["./i18n/translations/" + locale + ".ts"]?.default;
    if (!found) throw new Error("no catalog module for " + locale);
    catalogs.set(locale, found);
  }
  return found;
}
/** The catalog text for a key with its {placeholders} filled; fails while the key is missing. */
function text(locale: string, key: string, vars: Record<string, string | number> = {}): string {
  const value = catalog(locale)[key];
  expect(value, locale + " has no " + key).toBeTypeOf("string");
  return (value as string).replace(/\{([A-Za-z0-9_]+)\}/g, (match, name: string) => String(vars[name] ?? match));
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;
function mount(node: ReactElement): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root?.render(node));
  return container;
}

function projection(overrides: Partial<AgentProjection> = {}): AgentProjection {
  return {
    entries: [],
    counts: { total: 0, running: 0, needsYou: 0, failed: 0, done: 0 },
    loading: false,
    stale: false,
    complete: true,
    nativeAgentsTruncated: false,
    nativeAgentsDropped: 0,
    sourceRevision: 0,
    ...overrides,
  };
}

beforeEach(() => setWebLocaleForTest("ko"));
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

describe("thread view in Korean", () => {
  it("the running-agents chip counts in Korean", () => {
    const view = mount(createElement(AgentRunningChip, {
      projection: projection({ counts: { total: 6, running: 2, needsYou: 1, failed: 0, done: 3 } }),
      onReveal: () => {},
    }));
    const chip = view.querySelector("[data-testid=agent-running-chip]");
    expect(chip?.getAttribute("aria-label")).toBe(text("ko", "agents.chip.aria", { running: 2, needsYou: 1 }));
    expect(chip?.textContent).toContain(text("ko", "agents.chip.running", { count: 2 }));
    expect(chip?.textContent).toContain(text("ko", "agents.chip.needYou", { count: 1 }));
  });

  it("the Agents panel's empty state is Korean", () => {
    const view = mount(createElement(AgentsSurface, {
      projection: projection(),
      providers: [],
      visible: true,
      onOpenThread: () => {},
      loadDetail: async () => ({ kind: "unavailable" }) as never,
    }));
    expect(view.querySelector("section")?.getAttribute("aria-label")).toBe(text("ko", "agents.surfaceAria"));
    expect(view.textContent).toContain(text("ko", "agents.surface.emptyTitle"));
    expect(view.textContent).toContain(text("ko", "agents.surface.emptyBody"));
  });

  it("the timeline's loading skeleton and scroll-to-end pill are Korean", () => {
    const view = mount(createElement("div", null,
      createElement(TimelineReplaySkeleton),
      createElement(ScrollToEndButton, { onScrollToEnd: () => {} })));
    expect(view.querySelector("[data-timeline-replay-skeleton]")?.getAttribute("aria-label")).toBe(text("ko", "thread.loadingAria"));
    const pill = view.querySelector("[data-scroll-to-end]");
    expect(pill?.getAttribute("aria-label")).toBe(text("ko", "timeline.scrollToEnd"));
    expect(pill?.textContent).toBe(text("ko", "timeline.scrollToEnd"));
  });

  it("the fork menu on a response is Korean", () => {
    const view = mount(createElement(TurnForkMenu, {
      state: { sourceThreadId: "t1", runId: "r1", anchor: { x: 10, y: 10 }, inWorktree: false },
      busy: false,
      onForkCurrent: () => {},
      onForkNewWorktree: () => {},
      onClose: () => {},
    }));
    const menu = view.querySelector("[data-turn-fork-menu]");
    expect(menu?.getAttribute("aria-label")).toBe(text("ko", "timeline.fork.menuAria"));
    expect(view.querySelector("[data-turn-fork-option=same]")?.textContent).toBe(text("ko", "timeline.fork.here"));
    expect(view.querySelector("[data-turn-fork-option=worktree]")?.textContent).toBe(text("ko", "timeline.fork.newWorktree"));
  });

  it("the rail's More popover is Korean", () => {
    mount(createElement(RailMorePopover, {
      bots: [{ botId: "goat", name: "GOAT", line: "Main bot", role: "main", face: null }],
      railBots: ["goat"],
      onPinBot: () => {},
      onUnpinBot: () => {},
      destinations: [],
      onToggleDestination: () => {},
      onMoveDestination: () => {},
      onResetDestinations: () => {},
      isCustomized: true,
      onClose: () => {},
    }));
    const dialog = document.querySelector("[data-rail-more-popover]");
    expect(dialog?.getAttribute("aria-label")).toBe(text("ko", "rail.more.dialogAria"));
    expect(document.querySelector("[data-rail-section=bots]")?.getAttribute("aria-label")).toBe(text("ko", "rail.more.botsOnRail"));
    expect(document.querySelector("[data-rail-section=customize]")?.textContent).toContain(text("ko", "rail.more.resetDefaults"));
    expect(dialog?.textContent).toContain(text("ko", "rail.more.alwaysOnRail"));
  });

  it("a launch group's dot legend is Korean", () => {
    expect(launchDotLegend(["working", "finished", "finished"])).toBe(text("ko", "sidebar.launch.legend", {
      parts: [
        text("ko", "sidebar.launch.legendPart", { label: text("ko", "sidebar.launch.dot.running", { count: 1 }), color: text("ko", "sidebar.launch.color.blue") }),
        text("ko", "sidebar.launch.legendPart", { label: text("ko", "sidebar.launch.dot.done", { count: 2 }), color: text("ko", "sidebar.launch.color.green") }),
      ].join(" · "),
    }));
  });

  // The live "Working for 12s" line above a running turn (GOAT 1 hard-coded it in English).
  function workingRow(activity: { isCompacting?: boolean; isPreparingWorktree?: boolean }, createdAt: string | null) {
    return createElement(TimelineRowCtx.Provider, { value: { activeThreadEnvironmentId: "local" } as never },
      createElement(TimelineRowActivityCtx.Provider, {
        value: { isCompacting: false, isPreparingWorktree: false, backgroundWorktreeSetup: null, ...activity } as never,
      }, createElement(WorkingTimelineRow, { row: { kind: "working", id: "w1", createdAt } as never })));
  }

  it("the running turn's Working line is Korean, with its timer in Korean word order", () => {
    const view = mount(workingRow({}, new Date(Date.now() - 12_000).toISOString()));
    const timer = view.querySelector("span.tabular-nums")?.textContent ?? "";
    expect(timer).toMatch(/^\d+초$/);
    expect(view.textContent).toContain(text("ko", "timeline.workingFor", { duration: timer }));
    expect(view.textContent).not.toContain("Working for");
  });

  it("finished turns, subagents and work rows name their time in Korean units", () => {
    expect(mount(createElement(V1I18n, null, createElement(TurnFoldLabel, { status: "worked", duration: "4m 12s" }))).textContent).toContain("4분 12초");
    act(() => root?.unmount());
    expect(mount(createElement(SubagentElapsed, {
      agent: { status: "completed", startedAt: "2026-12-25T00:00:00.000Z", completedAt: "2026-12-25T00:02:05.000Z" },
    })).textContent).toBe("2분 5초");
    expect(formatWorkLogDuration(12_000, "ko")).toBe("12초");
    expect(formatWorkLogDuration(12_000, "en")).toBe("12s");
  });

  it("the Working line's setup, compacting and untimed states are Korean", () => {
    expect(mount(workingRow({ isPreparingWorktree: true }, null)).textContent).toContain(text("ko", "timeline.settingUpWorktree"));
    act(() => root?.unmount());
    expect(mount(workingRow({ isCompacting: true }, null)).textContent).toContain(text("ko", "context.compacting"));
    act(() => root?.unmount());
    expect(mount(workingRow({}, null)).textContent).toContain(text("ko", "timeline.working"));
  });
});

describe("thread view in Japanese", () => {
  it("the running-agents chip and the fork menu follow Japanese once its catalog loads", async () => {
    await loadWebLocale("ja");
    setWebLocaleForTest("ja");
    const view = mount(createElement("div", null,
      createElement(AgentRunningChip, {
        projection: projection({ counts: { total: 6, running: 3, needsYou: 0, failed: 0, done: 3 } }),
        onReveal: () => {},
      }),
      createElement(TurnForkMenu, {
        state: { sourceThreadId: "t1", runId: "r1", anchor: { x: 10, y: 10 }, inWorktree: true },
        busy: false,
        onForkCurrent: () => {},
        onForkNewWorktree: () => {},
        onClose: () => {},
      })));
    expect(view.querySelector("[data-testid=agent-running-chip]")?.textContent).toContain(text("ja", "agents.chip.running", { count: 3 }));
    expect(view.querySelector("[data-turn-fork-option=same]")?.textContent).toBe(text("ja", "timeline.fork.sameWorktree"));
  });
});

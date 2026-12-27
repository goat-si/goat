// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import * as DateTime from "effect/DateTime";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, RunId, ThreadId, TurnItemId } from "@goat2/contracts";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { emptyState } from "../host/store.ts";
import {
  TimelineRowActivityCtx,
  TimelineRowCtx,
  type TimelineRowActivityState,
  type TimelineRowSharedState,
  type TimelineWorkEntry,
} from "../components/chat/timelineRowContext.ts";
import {
  ToolActivityIconView,
  WORK_LOG_GLYPH_CLASS,
  type WorkEntryIconName,
} from "../components/chat/TimelineToolActivityIcon.tsx";
import {
  computeDeduplicatedWorkEntryIds,
  formatWorkLogDuration,
  workEntryDurationMs,
  workEntryGlyphKind,
} from "../components/chat/TimelineWorkEntryRow.logic.ts";
import { SimpleWorkEntryRow } from "../components/chat/TimelineWorkEntryRow.tsx";
import {
  WorkGroupSection,
  WorkGroupToggleTimelineRow,
} from "../components/chat/TimelineWorkGroupRows.tsx";
import { deriveMessagesTimelineRows } from "./messages-timeline/deriveRows.ts";
import { computeStableMessagesTimelineRows } from "./messages-timeline/rowStability.ts";
import {
  workEntryCommandDisplayParts,
  workEntryDisplayLabel,
} from "./messages-timeline/workEntryLabels.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("env");
const THREAD_ID = ThreadId.make("thread");
const RUN_ID = RunId.make("run");
const AT = "2026-12-17T12:00:00.000Z";
const AT_6S = "2026-12-17T12:00:06.000Z";
const AT_2S = "2026-12-17T12:00:02.000Z";

let mountedRoot: Root | null = null;
let mountedContainer: HTMLDivElement | null = null;

const fakeSnapshot = {
  state: emptyState(),
  connection: "open" as const,
  everConnected: true,
  disconnectCount: 0,
  fromCache: false,
  outbox: [],
  demo: null,
};
const fakeClient = {
  command: vi.fn(),
  getSnapshot: () => fakeSnapshot,
  subscribe: () => () => {},
  setDocumentHidden: () => {},
} as unknown as HostClient;

function mount(node: ReturnType<typeof createElement>): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      createElement(
        HostProvider as React.ComponentType<
          Omit<React.ComponentProps<typeof HostProvider>, "children"> & {
            children?: React.ReactNode;
          }
        >,
        { value: { client: fakeClient, now: () => new Date(AT), desktop: false, build: null } },
        node,
      ),
    );
  });
  mountedRoot = root;
  mountedContainer = container;
  return container;
}

afterEach(() => {
  if (mountedRoot) {
    act(() => {
      mountedRoot?.unmount();
    });
    mountedRoot = null;
  }
  mountedContainer?.remove();
  mountedContainer = null;
});

function makeCtx(overrides: Partial<TimelineRowSharedState> = {}): TimelineRowSharedState {
  return {
    activeThreadEnvironmentId: ENV_ID,
    threadRef: { environmentId: ENV_ID, threadId: THREAD_ID },
    markdownCwd: "/repo",
    resolvedTheme: "light",
    timestampFormat: "12-hour",
    routeThreadKey: "thread",
    workspaceRoot: "/repo",
    skills: [],
    runs: [],
    citationRequest: null,
    listRef: { current: null },
    findActive: false,
    onRevealMessage: () => false,
    onRevertToTurnCount: vi.fn(),
    onUseArtifactTemplate: vi.fn(),
    onSendAppMessage: undefined,
    onAppFullscreenChange: vi.fn(),
    onRunShellCommand: undefined,
    onImageExpand: vi.fn(),
    onOpenTurnDiff: undefined,
    renderHtmlRender: undefined,
    turnItemSource: undefined,
    onOpenThread: vi.fn(),
    workflowOpening: null,
    onForkFromRun: undefined,
    onRollbackCheckpoint: vi.fn(),
    onToggleTurnFold: vi.fn(),
    onToggleAttemptFold: vi.fn(),
    onFileOpen: vi.fn(),
    onFileDownload: vi.fn(),
    openPullRequest: vi.fn(),
    onToggleWorkGroup: vi.fn(),
    onToggleWorkEntry: vi.fn(),
    onCancelWorktreeSetup: null,
    onRetryCloudRun: null,
    retryableWorkspacePreparationRunIds: new Set(),
    onRetryWorkspacePreparation: null,
    onWorktreeSetupWorkLocally: null,
    onOpenWorktreeSetupTerminal: null,
    workGroupViewState: { scrollPositions: new Map(), expandedEntries: new Set() },
    ...overrides,
  };
}

const idleActivity: TimelineRowActivityState = {
  isWorking: false,
  isCompacting: false,
  isRevertingCheckpoint: false,
  activeTurnInProgress: false,
  awaitingUser: false,
  isPreparingWorktree: false,
  providerStartingLabel: null,
  latestRunId: null,
  liveAnswerPreview: null,
  backgroundWorktreeSetup: null,
};

function makeCommandEntry(
  id: string,
  command: string,
  extra: Partial<TimelineWorkEntry> = {},
  completedAtIso = AT_2S,
): TimelineWorkEntry {
  const item = {
    id: TurnItemId.make(id),
    threadId: THREAD_ID,
    runId: RUN_ID,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status: "completed" as const,
    title: command,
    startedAt: DateTime.makeUnsafe(AT),
    completedAt: DateTime.makeUnsafe(completedAtIso),
    updatedAt: DateTime.makeUnsafe(completedAtIso),
    type: "command_execution" as const,
    input: command,
    output: "ok",
    exitCode: 0,
  };
  return {
    id,
    createdAt: AT,
    runId: RUN_ID,
    label: command,
    command,
    tone: "tool",
    itemType: "command_execution",
    toolLifecycleStatus: "completed",
    structuredPayload: item as never,
    projectedItem: {
      position: 0,
      visibility: "local",
      sourceThreadId: THREAD_ID,
      sourceItemId: item.id,
      item: item as never,
    },
    ...extra,
  };
}

describe("Phase 09: Work-Log 6 Custom Micro-Glyphs & Same-Kind Mid-Dot Deduplication", () => {
  const iconToKind: Array<[WorkEntryIconName, string]> = [
    ["terminal", "command"],
    ["code", "command"],
    ["brain", "thought"],
    ["goat2", "orchestration"],
    ["bot", "orchestration"],
    ["hammer", "orchestration"],
    ["wrench", "orchestration"],
    ["zap", "orchestration"],
    ["pull-request", "orchestration"],
    ["device", "orchestration"],
    ["computer", "orchestration"],
    ["eye", "file"],
    ["folder", "file"],
    ["square-pen", "edit"],
    ["search", "search"],
    ["globe", "search"],
    ["browser", "search"],
    ["circle-alert", "alert"],
    ["message-circle", "prompt"],
    ["check", "info"],
    ["x", "error"],
  ];

  it.each(iconToKind)(
    "renders crisp 14px/1.5px custom SVG glyph for %s -> %s without solar command/brain/horn/wrench",
    (fallbackName, expectedGlyph) => {
      const host = mount(
        createElement(
          TimelineRowCtx.Provider,
          { value: makeCtx() },
          createElement(ToolActivityIconView, {
            icon: undefined,
            fallbackName,
            className: WORK_LOG_GLYPH_CLASS,
            muted: true,
          }),
        ),
      );
      const svg = host.querySelector("svg");
      expect(svg).not.toBeNull();
      expect(svg?.getAttribute("data-work-glyph")).toBe(expectedGlyph);
      expect(svg?.getAttribute("viewBox")).toBe("0 0 14 14");
      expect(svg?.getAttribute("stroke-width")).toBe("1.5");
      // Never stacks opacity-70 / brightness-60 on monochrome work-log glyphs.
      expect(svg?.getAttribute("class") ?? "").not.toContain("opacity-70");
      expect(svg?.getAttribute("class") ?? "").not.toContain("brightness-60");
      // Harmonized full-ink optical weight: no washed-out stroke-opacity mismatch on any glyph.
      expect(svg?.querySelector("[stroke-opacity]")).toBeNull();
      if (expectedGlyph === "orchestration") {
        // Sleek filled terminal nodes (r=1.25) instead of heavy stroked donuts that read 2x darker.
        const nodes = [...(svg?.querySelectorAll("circle") ?? [])];
        expect(nodes).toHaveLength(3);
        for (const circle of nodes) {
          expect(circle.getAttribute("r")).toBe("1.25");
          expect(circle.getAttribute("fill")).toBe("currentColor");
          expect(circle.getAttribute("stroke")).toBe("none");
        }
      }
    },
  );

  it("removes solar command/brain/toolbox/wrench and GoatWordmark imports from TimelineToolActivityIcon", () => {
    const source = readFileSync(
      resolve(import.meta.dirname, "../components/chat/TimelineToolActivityIcon.tsx"),
      "utf8",
    );
    expect(source).not.toContain("GoatWordmark");
    expect(source).not.toContain("BrainIcon");
    expect(source).not.toContain("TerminalIcon");
    expect(source).not.toContain("HammerIcon");
    expect(source).not.toContain("WrenchIcon");
  });

  it("deduplicates consecutive same-kind rows with a 3px mid-dot and breaks runs on failure or kind change", () => {
    const c1 = makeCommandEntry("c1", "pnpm lint");
    const c2 = makeCommandEntry("c2", "pnpm typecheck");
    const c3Failed = makeCommandEntry("c3", "pnpm test", { toolLifecycleStatus: "failed" });
    const c4 = makeCommandEntry("c4", "pnpm build");

    expect(workEntryGlyphKind(c1)).toBe("command");
    const dedup = computeDeduplicatedWorkEntryIds([c1, c2, c3Failed, c4], new Map());
    expect(dedup.has("c1")).toBe(false);
    expect(dedup.has("c2")).toBe(true);
    expect(dedup.has("c3")).toBe(false);
    expect(dedup.has("c4")).toBe(false);

    // Expanding c1 breaks the run so c2 restores its full glyph.
    const dedupAfterExpand = computeDeduplicatedWorkEntryIds(
      [c1, c2],
      new Map(),
      new Set(["c1"]),
    );
    expect(dedupAfterExpand.has("c2")).toBe(false);

    const host = mount(
      createElement(
        TimelineRowCtx.Provider,
        { value: makeCtx() },
        createElement(
          TimelineRowActivityCtx.Provider,
          { value: idleActivity },
          createElement(WorkGroupSection, {
            anchorKey: "g1",
            groupedEntries: [c1, c2],
            isExpandedToolGroup: false,
          }),
        ),
      ),
    );
    const rows = host.querySelectorAll("[data-work-entry-id]");
    expect(rows).toHaveLength(2);
    expect(rows[0]?.querySelector('[data-work-glyph="command"]')).not.toBeNull();
    expect(rows[0]?.querySelector('[data-work-glyph-dedup="true"]')).toBeNull();
    expect(rows[1]?.querySelector('[data-work-glyph-dedup="true"]')).not.toBeNull();
    expect(rows[1]?.querySelector('[data-work-glyph="command"]')).toBeNull();
    // INV-02: zero vertical left accent stripes.
    expect(host.innerHTML).not.toMatch(/border-l-2|border-s-2/);
  });
});

describe("Phase 10: Command Label Cleanup & Trailing Meta Alignment", () => {
  it("cleans shell wrappers, set -euo pipefail, and extracts workspace-relative cd directory", () => {
    const entry = makeCommandEntry(
      "cmd-1",
      '/bin/zsh -lc "set -euo pipefail && cd /repo/apps/web && pnpm typecheck"',
    );
    expect(workEntryCommandDisplayParts(entry, "/repo")).toEqual({
      text: "Ran pnpm typecheck",
      directory: "apps/web",
    });
    expect(workEntryDisplayLabel(entry, "/repo")).toBe("Ran pnpm typecheck in apps/web");

    // Workspace-root cd (including /repo/./) is omitted (no noisy "in ."); outside root "/" is preserved.
    const rootEntry = makeCommandEntry("cmd-root", '/bin/bash -lc "set -e; cd /repo && git status"');
    expect(workEntryCommandDisplayParts(rootEntry, "/repo")).toEqual({
      text: "Ran git status",
      directory: null,
    });
    expect(workEntryDisplayLabel(rootEntry, "/repo")).toBe("Ran git status");

    const dotRootEntry = makeCommandEntry("cmd-dot-root", "cd /repo/./ && git status");
    expect(workEntryCommandDisplayParts(dotRootEntry, "/repo")).toEqual({
      text: "Ran git status",
      directory: null,
    });

    const slashEntry = makeCommandEntry("cmd-slash", "cd / && ls");
    expect(workEntryCommandDisplayParts(slashEntry, "/repo")).toEqual({
      text: "Ran ls",
      directory: "/",
    });
  });

  it("omits pre-formatted displayLabel for lone command_execution in deriveRows so workspaceRoot applies", () => {
    const entry = makeCommandEntry(
      "cmd-lone",
      '/bin/zsh -lc "set -euo pipefail && cd /repo/apps/web && pnpm test"',
    );
    const rows = deriveMessagesTimelineRows({
      timelineEntries: [{ kind: "work", id: entry.id, createdAt: AT, entry }],
      expandedRunIds: new Set([RUN_ID]),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
    const workRow = rows.find((r) => r.kind === "work");
    expect(workRow?.kind).toBe("work");
    if (workRow?.kind === "work") {
      expect(workRow.displayLabel).toBeUndefined();
    }
  });

  it("renders subtle secondary 'in <dir>' suffix on SimpleWorkEntryRow", () => {
    const entry = makeCommandEntry(
      "cmd-render",
      '/bin/zsh -lc "set -euo pipefail && cd /repo/apps/web && pnpm typecheck"',
    );
    const host = mount(
      createElement(
        TimelineRowCtx.Provider,
        { value: makeCtx() },
        createElement(SimpleWorkEntryRow, { workEntry: entry, workspaceRoot: "/repo" }),
      ),
    );
    expect(host.textContent).toContain("Ran pnpm typecheck");
    const suffix = host.querySelector("[data-work-command-dir]");
    expect(suffix?.textContent).toBe("in apps/web");
    // Suffix must shrink rather than starving the primary command label in narrow panes.
    expect(suffix?.className).toContain("min-w-0");
    expect(suffix?.className).toContain("shrink");
    expect(suffix?.className).not.toContain("shrink-0");
  });

  it("gates work-log duration strictly at >= 5000ms (omitting sub-5s noise)", () => {
    expect(formatWorkLogDuration(null)).toBeNull();
    expect(formatWorkLogDuration(undefined)).toBeNull();
    expect(formatWorkLogDuration(3)).toBeNull();
    expect(formatWorkLogDuration(1_000)).toBeNull();
    expect(formatWorkLogDuration(4_999)).toBeNull();
    expect(formatWorkLogDuration(5_000)).toBe("5.0s");
    expect(formatWorkLogDuration(12_000)).toBe("12s");

    const fast = makeCommandEntry("fast", "git status");
    expect(workEntryDurationMs(fast)).toBe(2_000);
    expect(formatWorkLogDuration(workEntryDurationMs(fast))).toBeNull();

    const slow = makeCommandEntry("slow", "pnpm build", {}, AT_6S);
    expect(workEntryDurationMs(slow)).toBe(6_000);

    const fastHost = mount(
      createElement(
        TimelineRowCtx.Provider,
        { value: makeCtx() },
        createElement(SimpleWorkEntryRow, { workEntry: fast, workspaceRoot: "/repo" }),
      ),
    );
    expect(fastHost.querySelector("[data-work-duration]")).toBeNull();

    const slowHost = mount(
      createElement(
        TimelineRowCtx.Provider,
        { value: makeCtx() },
        createElement(SimpleWorkEntryRow, { workEntry: slow, workspaceRoot: "/repo" }),
      ),
    );
    expect(slowHost.querySelector("[data-work-duration]")?.textContent).toBe("6.0s");
  });

  it("renders WorkGroupHeader with always-visible timestamp, chevron, and duration >= 5s + tracks durationMs stability", () => {
    const row = {
      kind: "work-toggle" as const,
      id: "work-toggle:g1",
      createdAt: AT,
      groupId: "work-group:g1",
      hiddenCount: 2,
      expanded: false,
      summary: "Ran 2 commands",
      summaryKind: "command" as const,
      hasFailure: false,
      durationMs: 6_500,
    };
    const host = mount(
      createElement(
        TimelineRowCtx.Provider,
        { value: makeCtx() },
        createElement(
          TimelineRowActivityCtx.Provider,
          { value: idleActivity },
          createElement(WorkGroupToggleTimelineRow, { row }),
        ),
      ),
    );
    expect(host.querySelector("[data-work-duration]")?.textContent).toBe("6.5s");
    expect(host.querySelector("[data-work-chevron]")).not.toBeNull();
    // Always-visible timestamp has static opacity-100.
    expect(host.querySelector(".work-log-trailing")?.innerHTML).toContain("opacity-100");

    // rowStability detects durationMs changes.
    const prev = computeStableMessagesTimelineRows([row], { byId: new Map(), result: [] });
    const next = computeStableMessagesTimelineRows([{ ...row, durationMs: 9_000 }], prev);
    expect(next.result[0]).not.toBe(prev.result[0]);
  });

  it("obeys INV-10: zero live-tool-shine and strictly compositor-only TimelineWorkLog.css", () => {
    const groupRowsSource = readFileSync(
      resolve(import.meta.dirname, "../components/chat/TimelineWorkGroupRows.tsx"),
      "utf8",
    );
    expect(groupRowsSource).not.toContain("live-tool-shine");

    const css = readFileSync(
      resolve(import.meta.dirname, "../components/chat/TimelineWorkLog.css"),
      "utf8",
    );
    expect(css).not.toMatch(/\bbackground-position\b/);
    expect(css).not.toMatch(/\bborder-left\b|\bborder-inline-start\b/);
    expect(css).not.toMatch(/\bwill-change\b/);
    const keyframes = [...css.matchAll(/@keyframes\s+[\w-]+\s*\{([\s\S]*?)\n\}/g)];
    expect(keyframes.length).toBeGreaterThanOrEqual(1);
    for (const [, body = ""] of keyframes) {
      expect(body).not.toMatch(/\b(?:height|width|top|left|right|bottom|margin|padding|background-position|box-shadow|filter)\s*:/);
      expect(body).toMatch(/\b(?:transform|opacity)\s*:/);
    }
    expect(css).toContain("var(--visible-animation-state, paused)");
    expect(css).toContain('html[data-motion-rest="true"]');
    expect(css).toContain("@media (prefers-reduced-motion: reduce)");
    expect(css).toContain('html[data-reduced-motion="true"]');
    expect(css).toContain("@media (forced-colors: active)");
    expect(css).toContain("CanvasText");
  });
});

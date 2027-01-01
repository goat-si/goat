// @vitest-environment jsdom
import { act, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DateTime } from "effect";
import { EnvironmentId, RunId, ThreadId, TurnItemId, type OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { HostProvider } from "../../host/HostProvider.tsx";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { TimelineRowActivityCtx, TimelineRowCtx, type TimelineRow, type TimelineRowActivityState, type TimelineRowSharedState, type WorkGroupViewState } from "./timelineRowContext.ts";
import { SimpleWorkEntryRow } from "./TimelineWorkEntryRow.tsx";
import { V2EventTimelineRow } from "./TimelineV2EventRow.tsx";
import { FileChangeInlineDiff } from "./FileChangeInlineDiff.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const envId = EnvironmentId.make("goat2-local"), threadId = ThreadId.make("t-persist"), runId = RunId.make("run-1");
const threadRef = scopeThreadRef(envId, threadId), ts = DateTime.makeUnsafe("2026-12-29T01:00:00.000Z");
let container: HTMLDivElement, root: Root;

beforeEach(() => {
  if (typeof window.matchMedia !== "function") Object.defineProperty(window, "matchMedia", { writable: true, value: () => ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {}, addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.restoreAllMocks(); });

const sharedFor = (workGroupViewState: WorkGroupViewState) => ({
  citationRequest: null, listRef: createRef(), timestampFormat: "24-hour", routeThreadKey: "t-persist", threadRef, markdownCwd: "/repo", resolvedTheme: "light", workspaceRoot: "/repo", skills: [], runs: [], activeThreadEnvironmentId: envId,
  onRevertToTurnCount: () => {}, onUseArtifactTemplate: () => {}, onAppFullscreenChange: () => {}, findActive: false, onRevealMessage: () => false, onImageExpand: () => {}, onOpenTurnDiff: () => {}, onOpenThread: () => {}, workflowOpening: null, onRollbackCheckpoint: () => {}, onToggleTurnFold: () => {}, onToggleAttemptFold: () => {}, onFileOpen: () => {}, onFileDownload: () => {}, openPullRequest: () => {}, onToggleWorkGroup: () => {}, onToggleWorkEntry: () => {}, onCancelWorktreeSetup: null, onRetryCloudRun: null, retryableWorkspacePreparationRunIds: new Set(), onRetryWorkspacePreparation: null, onWorktreeSetupWorkLocally: null, onOpenWorktreeSetupTerminal: null, workGroupViewState,
}) as unknown as TimelineRowSharedState;
const idle = { isWorking: false, isCompacting: false, isRevertingCheckpoint: false, activeTurnInProgress: false, awaitingUser: false, isPreparingWorktree: false, providerStartingLabel: null, latestRunId: null, liveAnswerPreview: null, backgroundWorktreeSetup: null } satisfies TimelineRowActivityState;

describe("Standalone work/error row persistence and inline diff retry", () => {
  it("persists standalone SimpleWorkEntryRow and V2EventTimelineRow error disclosure across remounts", () => {
    const viewState: WorkGroupViewState = { scrollPositions: new Map(), expandedEntries: new Set() };
    const shared = sharedFor(viewState);
    const workEntry = { id: "work-1", createdAt: "2026-12-29T01:00:00.000Z", label: "Ran ls", detail: "a.ts", command: "ls", tone: "tool" as const, itemType: "command_execution" as const };
    const errRow: Extract<TimelineRow, { kind: "event" }> = {
      kind: "event", id: "event-err-1", createdAt: "2026-12-29T01:00:00.000Z",
      projectedItem: { position: 0, visibility: "local", sourceThreadId: threadId, sourceItemId: TurnItemId.make("err-1"), item: { id: TurnItemId.make("err-1"), threadId, runId, nodeId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 0, title: null, type: "error", status: "failed", startedAt: ts, completedAt: ts, updatedAt: ts, failure: { class: "provider_error", code: "boom", message: "Broken", retryable: false, resetAt: null } } },
    };
    const hostClient = new HostClient(new FakeHost(demoWorld(), {}), { outbox: memoryStorage(), cache: null, demo: "test" });
    const renderBoth = () => act(() => root.render(<HostProvider value={{ client: hostClient, now: () => new Date(), desktop: false, build: null }}><V1Boundary><TimelineRowCtx.Provider value={shared}><TimelineRowActivityCtx.Provider value={idle}><SimpleWorkEntryRow workEntry={workEntry} workspaceRoot="/repo" /><V2EventTimelineRow row={errRow} /></TimelineRowActivityCtx.Provider></TimelineRowCtx.Provider></V1Boundary></HostProvider>));
    try {
      renderBoth();
      const toggle = container.querySelector<HTMLElement>('[role="button"]')!;
      const details = container.querySelector<HTMLDetailsElement>("[data-v2-event-disclosure='true']")!;
      expect(toggle.getAttribute("aria-expanded")).toBe("false");
      expect(details.open).toBe(false);
      act(() => { toggle.click(); details.open = true; details.dispatchEvent(new Event("toggle")); });
      act(() => root.unmount());
      root = createRoot(container);
      renderBoth();
      expect(container.querySelector<HTMLElement>('[role="button"]')?.getAttribute("aria-expanded")).toBe("true");
      expect(container.querySelector<HTMLDetailsElement>("[data-v2-event-disclosure='true']")?.open).toBe(true);
    } finally { hostClient.close(); }
  });

  it("shows Retry on FileChangeInlineDiff load failure and reloads on click", async () => {
    let attempts = 0;
    const vcsDiff = vi.fn(async () => (++attempts === 1 ? Promise.reject(new Error("network hiccup")) : { state: "ready", from: "aaa", to: "bbb", files: [{ path: "src/app.ts", additions: 1, deletions: 0 }] }));
    const vcsPatch = vi.fn(async () => ({ patch: "diff --git a/src/app.ts b/src/app.ts\n--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1,1 +1,2 @@\n const a = 1;\n+const b = 2;" }));
    const fakeClient = { vcsDiff, vcsPatch, setDocumentHidden: () => {} } as unknown as HostClient;
    const projectedItem: OrchestrationV2ProjectedTurnItem = { position: 0, visibility: "local", sourceThreadId: threadId, sourceItemId: TurnItemId.make("fc-1"), item: { id: TurnItemId.make("fc-1"), threadId, runId, nodeId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 0, title: null, type: "file_change", status: "completed", startedAt: ts, completedAt: ts, updatedAt: ts, fileName: "src/app.ts", changes: [{ path: "src/app.ts", operation: "update" }], patchOmitted: false } };
    await act(async () => { root.render(<HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}><V1Boundary><FileChangeInlineDiff threadRef={threadRef} projectedItem={projectedItem} runId={runId} workspaceRoot="/repo" resolvedTheme="light" onOpenTurnDiff={() => {}} /></V1Boundary></HostProvider>); await Promise.resolve(); await Promise.resolve(); });
    expect(container.textContent).toContain("network hiccup");
    const retry = [...container.querySelectorAll("button")].find((b) => b.textContent?.toLowerCase().includes("retry"))!;
    await act(async () => { retry.click(); await Promise.resolve(); await Promise.resolve(); });
    expect(vcsDiff).toHaveBeenCalledTimes(2);
    expect(vcsPatch).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-file-change-inline-diff]")).not.toBeNull();
  });
});

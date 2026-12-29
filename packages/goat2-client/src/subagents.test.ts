import { describe, expect, it } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import {
  applyChildReportedDraft,
  applyChildStartedDraft,
  buildDelegatedTaskSource,
  classifyChildCompletionWake,
  combineWakeOutcomes,
  driverNamedByInstance,
  driverNamedByModel,
  resolveFallbackProviderDriver,
  formatCoalescedWakeSummary,
  isNewerSubagentRecord,
  isTerminalSubagentStatus,
  mapSubagentStatusToTurnItemStatus,
  mapTurnItemStatusToSubagentStatus,
  mergeNativeSubagentCandidate,
  parseRunIdFromByItemId,
  resolveChildCardSubagentStatus,
  resolveChildWakeTitle,
  resolveEffectiveChildTiming,
  shouldClearChildStartedAt,
  type ChildSubagentDraft,
  type NativeSubagentCandidate,
  type SubagentTimePort,
} from "./subagents.ts";

const msPort: SubagentTimePort<number> = {
  parse: (value) => {
    if (value == null) return null;
    const ms = Date.parse(value);
    return Number.isFinite(ms) ? ms : null;
  },
  toEpochMs: (value) => value,
};

const makeCard = (overrides: Partial<ThreadCard> = {}): ThreadCard => ({
  id: "child-1",
  kind: "worker",
  title: "Child worker",
  projectId: "proj-1",
  botId: null,
  parent: { threadId: "parent-1", byItemId: "mcp:run-1:tool-1" },
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  engineRef: null,
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "",
  children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer",
  archivedAt: null,
  updatedAt: "2026-12-08T00:01:00.000Z",
  epoch: "ep-1",
  appliedSeq: 1,
  cardSeq: 1,
  ...overrides,
});

describe("wake classification, title, source, outcome, and coalesced summary", () => {
  it("classifies child completion wakes purely on caller-supplied reportedStatus and header", () => {
    // Non-child inputs are never child wakes, even if text mimics header
    expect(
      classifyChildCompletionWake({
        fromKind: "user",
        text: '[child thread c1 "Worker" finished: completed]\ndone',
        childThreadId: "c1",
        reportedStatus: "completed",
      }),
    ).toEqual({ isWake: false, header: null, reportedStatus: undefined });

    // Report-before-accept: reportedStatus wins even with plain text
    expect(
      classifyChildCompletionWake({
        fromKind: "child",
        text: "Worker finished cleanly",
        childThreadId: "c1",
        reportedStatus: "failed",
      }),
    ).toEqual({ isWake: true, header: null, reportedStatus: "failed" });

    // Checkpoint wake header without prior child.reported
    expect(
      classifyChildCompletionWake({
        fromKind: "child",
        text: '[child thread c1 "Audit" finished: interrupted]\nstopped',
        childThreadId: "c1",
      }),
    ).toEqual({
      isWake: true,
      header: { childThreadId: "c1", title: "Audit", status: "interrupted" },
      reportedStatus: "interrupted",
    });

    // Mismatched header childThreadId with no reportedStatus is NOT a wake
    expect(
      classifyChildCompletionWake({
        fromKind: "child",
        text: '[child thread c-other "Audit" finished: completed]\nok',
        childThreadId: "c1",
      }),
    ).toEqual({ isWake: false, header: null, reportedStatus: undefined });

    // origin.report / remote dispatch text without report or header stays non-wake
    expect(
      classifyChildCompletionWake({
        fromKind: "child",
        text: "<remote_reports>\nThread lane-1 (progress): done\n</remote_reports>",
        childThreadId: "lane-1",
      }),
    ).toEqual({ isWake: false, header: null, reportedStatus: undefined });
  });

  it("resolves wake title while preserving caller-normalized childThreadId fallback", () => {
    expect(resolveChildWakeTitle("  Card Title  ", "Fallback", "c1")).toBe("Card Title");
    expect(resolveChildWakeTitle("   ", "  Fallback  ", "c1")).toBe("Fallback");
    expect(resolveChildWakeTitle(null, "", "c1")).toBe("c1");
    expect(resolveChildWakeTitle(null, "", "goat2-remote:node:c1")).toBe("goat2-remote:node:c1");
    expect(resolveChildWakeTitle(null, "", "")).toBe("subagent");
    expect(resolveChildWakeTitle(undefined, undefined, undefined)).toBe("subagent");
  });

  it("builds delegated task source, combines outcomes, and formats single and coalesced summaries", () => {
    const single = [{ taskId: "c1", childThreadId: "c1", title: "Review", outcome: "completed" as const }];
    expect(buildDelegatedTaskSource(single)).toEqual({
      kind: "delegated_task",
      taskIds: ["c1"],
      childThreadId: "c1",
    });
    expect(formatCoalescedWakeSummary(single)).toBe('Delegated task "Review" finished');

    const noChild = [{ taskId: "input:1", childThreadId: undefined, title: "subagent", outcome: "failed" as const }];
    expect(buildDelegatedTaskSource(noChild)).toEqual({ kind: "delegated_task", taskIds: ["input:1"] });
    expect("childThreadId" in buildDelegatedTaskSource(noChild)).toBe(false);
    expect(formatCoalescedWakeSummary(noChild)).toBe('Delegated task "subagent" failed');

    const mixed = [
      { taskId: "c1", childThreadId: "c1", title: "One", outcome: "completed" as const },
      { taskId: "c2", childThreadId: "c2", title: "Two", outcome: "failed" as const },
    ];
    expect(buildDelegatedTaskSource(mixed)).toEqual({ kind: "delegated_task", taskIds: ["c1", "c2"] });
    expect(combineWakeOutcomes(mixed)).toBe("failed");
    expect(formatCoalescedWakeSummary(mixed)).toBe("2 delegated tasks finished: One, Two");

    const allCancelled = [
      { taskId: "c1", childThreadId: "c1", title: "One", outcome: "cancelled" as const },
      { taskId: "c2", childThreadId: "c1", title: "Two", outcome: "cancelled" as const },
    ];
    expect(buildDelegatedTaskSource(allCancelled)).toEqual({
      kind: "delegated_task",
      taskIds: ["c1", "c2"],
      childThreadId: "c1",
    });
    expect(combineWakeOutcomes(allCancelled)).toBe("cancelled");
    expect(formatCoalescedWakeSummary(allCancelled)).toBe("2 delegated tasks stopped: One, Two");
  });
});

describe("subagent status, driver inference, duration guard, and precedence", () => {
  it("parses run ids, maps statuses, infers instance drivers, and checks duration guard", () => {
    expect(parseRunIdFromByItemId("mcp:run-42:tool-7")).toBe("run-42");
    expect(parseRunIdFromByItemId("mcp:  :tool-7")).toBeNull();
    expect(parseRunIdFromByItemId("tool-7")).toBeNull();
    expect(parseRunIdFromByItemId(null)).toBeNull();

    expect(mapTurnItemStatusToSubagentStatus("waiting")).toBe("waiting");
    expect(mapTurnItemStatusToSubagentStatus("unknown_status")).toBe("running");
    expect(mapSubagentStatusToTurnItemStatus("idle")).toBe("completed");
    expect(mapSubagentStatusToTurnItemStatus("waiting")).toBe("waiting");

    expect(isTerminalSubagentStatus("completed")).toBe(true);
    expect(isTerminalSubagentStatus("failed")).toBe(true);
    expect(isTerminalSubagentStatus("cancelled")).toBe(true);
    expect(isTerminalSubagentStatus("interrupted")).toBe(true);
    expect(isTerminalSubagentStatus("running")).toBe(false);
    expect(isTerminalSubagentStatus("idle")).toBe(false);

    expect(driverNamedByInstance("codex")).toBe("codex");
    expect(driverNamedByInstance("Claude-Work")).toBe("claudeAgent");
    expect(driverNamedByInstance("claudeagent_1")).toBe("claudeAgent");
    expect(driverNamedByInstance("grok:prod")).toBe("grok");
    expect(driverNamedByInstance("cursor")).toBe("cursor");
    expect(driverNamedByInstance("cursorCloud")).toBe("cursor");
    expect(driverNamedByInstance("gemini-cli")).toBe("gemini");
    expect(driverNamedByInstance("geminiCli")).toBe("gemini");
    expect(driverNamedByInstance("codexx")).toBeNull();
    expect(driverNamedByInstance("custom")).toBeNull();

    expect(shouldClearChildStartedAt(null, "2026-12-08T00:00:05.000Z")).toBe(false);
    expect(shouldClearChildStartedAt("2026-12-08T00:00:05.000Z", "2026-12-08T00:00:05.000Z")).toBe(true);
    expect(shouldClearChildStartedAt("2026-12-08T00:00:06.000Z", "2026-12-08T00:00:05.000Z")).toBe(true);
    expect(shouldClearChildStartedAt("2026-12-08T00:00:04.000Z", "2026-12-08T00:00:05.000Z")).toBe(false);
  });

  it("resolves child card status across fenced, archived, active, queued, needs_you, failed, and idle states", () => {
    expect(resolveChildCardSubagentStatus(makeCard({ fenced: { at: "2026-12-08T00:01:00.000Z", reason: "log_write_failed" } }))).toBe("interrupted");
    expect(resolveChildCardSubagentStatus(makeCard({ archivedAt: "2026-12-08T00:00:00.000Z", latestRunOutcome: "failed" }))).toBe("failed");
    expect(resolveChildCardSubagentStatus(makeCard({ archivedAt: "2026-12-08T00:00:00.000Z" }), "interrupted_by_restart")).toBe("interrupted");
    expect(resolveChildCardSubagentStatus(makeCard({ archivedAt: "2026-12-08T00:00:00.000Z" }))).toBe("completed");
    expect(resolveChildCardSubagentStatus(makeCard({ status: "needs_you" }))).toBe("waiting");
    expect(resolveChildCardSubagentStatus(makeCard({ status: "queued" }))).toBe("pending");
    expect(resolveChildCardSubagentStatus(makeCard({ activeRunId: "r1", status: "idle" }))).toBe("running");
    expect(resolveChildCardSubagentStatus(makeCard({ status: "failed" }))).toBe("failed");
    expect(resolveChildCardSubagentStatus(makeCard({ status: "idle" }), "failed")).toBe("failed");
    expect(resolveChildCardSubagentStatus(makeCard({ status: "idle", latestRunOutcome: "completed" }))).toBe("completed");
    expect(resolveChildCardSubagentStatus(makeCard({ status: "idle" }))).toBe("idle");
  });

  it("supports both Web extended terminal vocabulary and phone normalized vocabulary in isNewerSubagentRecord", () => {
    const webTerminal = (status: string) =>
      ["completed", "failed", "cancelled", "interrupted", "interrupted_by_restart", "stopped_by_person"].includes(status);

    // Equal seq + equal time: Web treats interrupted_by_restart and stopped_by_person as terminal
    expect(
      isNewerSubagentRecord(
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: webTerminal("running") },
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: webTerminal("interrupted_by_restart") },
      ),
    ).toBe(true);
    expect(
      isNewerSubagentRecord(
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: webTerminal("running") },
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: webTerminal("stopped_by_person") },
      ),
    ).toBe(true);

    // Phone maps unknown statuses to "running" (non-terminal)
    expect(
      isNewerSubagentRecord(
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: isTerminalSubagentStatus(mapTurnItemStatusToSubagentStatus("running")) },
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: isTerminalSubagentStatus(mapTurnItemStatusToSubagentStatus("interrupted_by_restart")) },
      ),
    ).toBe(false);

    // Equal terminal/non-terminal records return false
    expect(
      isNewerSubagentRecord(
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: true },
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: true },
      ),
    ).toBe(false);

    // Higher seq beats higher timestamp
    expect(
      isNewerSubagentRecord(
        { lastSeq: 4, updatedAtMs: 9999, isTerminal: true },
        { lastSeq: 5, updatedAtMs: 1000, isTerminal: false },
      ),
    ).toBe(true);
  });
});

describe("child draft fold, timing reconciliation, and native merge", () => {
  it("folds child.started / child.reported with seq guards and restart clearing", () => {
    const drafts = new Map<string, ChildSubagentDraft<number>>();
    const reports = new Map<string, string>();

    expect(
      applyChildStartedDraft(drafts, reports, { seq: 10, childThreadId: "c1", runId: "r1", task: "first", at: 1000 }),
    ).toBe(true);
    expect(
      applyChildReportedDraft(drafts, reports, {
        seq: 12,
        childThreadId: "c1",
        runId: "r1",
        status: "completed",
        summary: "done",
        at: 2000,
      }),
    ).toBe(true);
    expect(reports.get("c1")).toBe("completed");

    // Stale or duplicate child.started is ignored and preserves report state
    expect(
      applyChildStartedDraft(drafts, reports, { seq: 10, childThreadId: "c1", runId: "r1", task: "dup", at: 1000 }),
    ).toBe(false);
    expect(
      applyChildStartedDraft(drafts, reports, { seq: 12, childThreadId: "c1", runId: "r1", task: "same-seq", at: 2000 }),
    ).toBe(false);
    expect(reports.get("c1")).toBe("completed");
    expect(drafts.get("c1")?.status).toBe("completed");

    // Newer child.started restarts draft and clears report map
    expect(
      applyChildStartedDraft(drafts, reports, { seq: 15, childThreadId: "c1", runId: null, task: "round 2", at: 3000 }),
    ).toBe(true);
    expect(reports.has("c1")).toBe(false);
    expect(drafts.get("c1")).toMatchObject({
      seq: 10,
      lastSeq: 15,
      runId: "r1",
      task: "round 2",
      status: "running",
      result: null,
      startedAt: 3000,
      completedAt: null,
    });

    // Older child.reported after restart is ignored
    expect(
      applyChildReportedDraft(drafts, reports, {
        seq: 14,
        childThreadId: "c1",
        runId: "r1",
        status: "failed",
        summary: "stale",
        at: 2500,
      }),
    ).toBe(false);
    expect(reports.has("c1")).toBe(false);
  });

  it("reconciles child timing across restart, fence, newer card failure, and settled idle fallback", () => {
    const restartedDraft: ChildSubagentDraft<number> = {
      seq: 1,
      lastSeq: 5,
      childThreadId: "c1",
      runId: "r2",
      task: "round 2",
      status: "running",
      result: null,
      startedAt: Date.parse("2026-12-08T00:05:00.000Z"),
      completedAt: null,
      updatedAt: Date.parse("2026-12-08T00:05:00.000Z"),
    };
    // Stale completed card older than restart keeps running
    const staleCard = makeCard({
      status: "idle",
      latestRunOutcome: "completed",
      latestRunCompletedAt: "2026-12-08T00:02:00.000Z",
      updatedAt: "2026-12-08T00:02:00.000Z",
    });
    expect(resolveEffectiveChildTiming(restartedDraft, staleCard, msPort).status).toBe("running");

    // Fenced card overrides even when older than restart
    const fencedCard = makeCard({
      fenced: { at: "2026-12-08T00:02:00.000Z", reason: "log_write_failed" },
      updatedAt: "2026-12-08T00:02:00.000Z",
      latestAnswerExcerpt: "partial",
    });
    expect(resolveEffectiveChildTiming(restartedDraft, fencedCard, msPort)).toMatchObject({
      status: "interrupted",
      result: "partial",
    });

    // Newer failed card overrides earlier completed draft
    const completedDraft: ChildSubagentDraft<number> = {
      ...restartedDraft,
      status: "completed",
      reportedStatus: "completed",
      completedAt: Date.parse("2026-12-08T00:06:00.000Z"),
      updatedAt: Date.parse("2026-12-08T00:06:00.000Z"),
    };
    const newerFailedCard = makeCard({
      status: "failed",
      updatedAt: "2026-12-08T00:07:00.000Z",
    });
    expect(resolveEffectiveChildTiming(completedDraft, newerFailedCard, msPort).status).toBe("failed");
  });

  it("merges native subagent candidates across completed and live reopen events", () => {
    const base: NativeSubagentCandidate<number> = {
      subagentId: "s1",
      origin: "provider_native",
      driver: "codex",
      providerInstanceId: "codex",
      runId: "r1",
      childThreadId: null,
      status: "completed",
      title: "Planner",
      prompt: "plan",
      model: "gpt-5",
      result: "ok",
      startedAt: 1000,
      completedAt: 2000,
      updatedAt: 2000,
      lastSeq: 5,
    };

    // Live item with older timestamp does not overwrite completed
    const staleLive: NativeSubagentCandidate<number> = {
      ...base,
      status: "running",
      title: null,
      prompt: "",
      model: null,
      result: null,
      startedAt: 1500,
      completedAt: null,
      updatedAt: 1500,
      lastSeq: 0,
    };
    expect(
      mergeNativeSubagentCandidate(base, staleLive, { isLive: true, activeRunId: "r1", toEpochMs: (x) => x }),
    ).toBe(base);

    // Live item with newer timestamp reopens completed -> running while keeping metadata and widest span
    const reopened = mergeNativeSubagentCandidate(
      base,
      { ...staleLive, updatedAt: 3000, startedAt: 2500 },
      { isLive: true, activeRunId: "r1", toEpochMs: (x) => x },
    );
    expect(reopened).toMatchObject({
      status: "running",
      title: "Planner",
      prompt: "plan",
      model: "gpt-5",
      startedAt: 1000,
      updatedAt: 3000,
      lastSeq: 5,
    });
  });

  it("preserves monotonic seq and report-map invariants over 500 seeded child event traces", () => {
    let seed = 0x517cc1b7;
    const nextInt = (max: number) => {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      return seed % max;
    };
    const statuses = ["completed", "failed", "interrupted", "interrupted_by_restart", "unknown"] as const;

    for (let t = 0; t < 500; t++) {
      const drafts = new Map<string, ChildSubagentDraft<number>>();
      const reports = new Map<string, string>();
      for (let step = 0; step < 25; step++) {
        const childThreadId = `c-${nextInt(3)}`;
        const seq = 1 + nextInt(20);
        const beforeSeq = drafts.get(childThreadId)?.lastSeq ?? -1;
        if (nextInt(2) === 0) {
          const applied = applyChildStartedDraft(drafts, reports, {
            seq,
            childThreadId,
            runId: nextInt(2) === 0 ? `r-${nextInt(2)}` : null,
            task: `task-${step}`,
            at: 1000 + step * 10,
          });
          const after = drafts.get(childThreadId)!;
          expect(after.lastSeq).toBeGreaterThanOrEqual(beforeSeq);
          if (applied) {
            expect(after.status).toBe("running");
            expect(reports.has(childThreadId)).toBe(false);
          }
        } else {
          const status = statuses[nextInt(statuses.length)]!;
          const applied = applyChildReportedDraft(drafts, reports, {
            seq,
            childThreadId,
            runId: `r-${nextInt(2)}`,
            status,
            summary: nextInt(2) === 0 ? `sum-${step}` : "",
            at: 1000 + step * 10,
          });
          const after = drafts.get(childThreadId)!;
          expect(after.lastSeq).toBeGreaterThanOrEqual(beforeSeq);
          if (applied) {
            expect(reports.get(childThreadId)).toBe(status);
            expect(isTerminalSubagentStatus(after.status)).toBe(true);
          }
        }
      }
    }
  });

  it("classifies aside, acpRegistry, claudeCloud, and devinCloud instance ids without misclassifying claude-cloud", () => {
    expect(driverNamedByInstance("aside")).toBe("aside");
    expect(driverNamedByInstance("aside-work")).toBe("aside");
    expect(driverNamedByInstance("aside:2")).toBe("aside");
    expect(driverNamedByInstance("acpRegistry")).toBe("acpRegistry");
    expect(driverNamedByInstance("acpRegistry_kimi_code")).toBe("acpRegistry");
    expect(driverNamedByInstance("acp-registry-1")).toBe("acpRegistry");
    expect(driverNamedByInstance("claudeCloud")).toBe("claudeCloud");
    expect(driverNamedByInstance("claude-cloud")).toBe("claudeCloud");
    expect(driverNamedByInstance("claude-cloud-1")).toBe("claudeCloud");
    expect(driverNamedByInstance("claude_cloud_team")).toBe("claudeCloud");
    expect(driverNamedByInstance("devinCloud")).toBe("devinCloud");
    expect(driverNamedByInstance("devin-cloud-1")).toBe("devinCloud");
    expect(driverNamedByInstance("devin")).toBe("devinCloud");
    expect(driverNamedByInstance("devin-work")).toBe("devinCloud");
    // Existing Claude local instances still resolve to claudeAgent.
    expect(driverNamedByInstance("claude")).toBe("claudeAgent");
    expect(driverNamedByInstance("claude-work")).toBe("claudeAgent");
  });

  it("normalizes remote numbered provider accounts (antigravity-3, codex-2, digit suffixes) and infers from model names", () => {
    expect(driverNamedByInstance("antigravity-2")).toBe("antigravity");
    expect(driverNamedByInstance("antigravity-3")).toBe("antigravity");
    expect(driverNamedByInstance("antigravity_3")).toBe("antigravity");
    expect(driverNamedByInstance("antigravity3")).toBe("antigravity");
    expect(driverNamedByInstance("codex-2")).toBe("codex");
    expect(driverNamedByInstance("codex2")).toBe("codex");
    expect(driverNamedByInstance("claude-2")).toBe("claudeAgent");
    expect(driverNamedByInstance("claude-agent-2")).toBe("claudeAgent");
    expect(driverNamedByInstance("claudeAgent2")).toBe("claudeAgent");
    expect(driverNamedByInstance("grok-2")).toBe("grok");
    expect(driverNamedByInstance("opencode-2")).toBe("opencode");
    expect(driverNamedByInstance("aside-2")).toBe("aside");
    expect(driverNamedByInstance("codexx")).toBeNull();

    expect(driverNamedByModel("gemini-4-neon")).toBe("antigravity");
    expect(driverNamedByModel("gemini-4-carbon")).toBe("antigravity");
    expect(driverNamedByModel("ag/claude-opus-5-5")).toBe("antigravity");
    expect(driverNamedByModel("claude-opus-5-5")).toBe("claudeAgent");
    expect(driverNamedByModel("anthropic/claude-sonnet-4-6")).toBe("claudeAgent");
    expect(driverNamedByModel("gpt-6.1-sol")).toBe("codex");
    expect(driverNamedByModel("openai/o3-mini")).toBe("codex");
    expect(driverNamedByModel("grok-4")).toBe("grok");
    expect(driverNamedByModel("custom-local-model")).toBeNull();

    expect(
      resolveFallbackProviderDriver({
        driver: "antigravity",
        providerInstanceId: "work",
        model: "gpt-6.1-sol",
      }),
    ).toBe("antigravity");
    expect(
      resolveFallbackProviderDriver({
        driver: { acpRegistry: { agentId: "kimi" } },
        providerInstanceId: "work",
      }),
    ).toBe("acpRegistry");
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "antigravity-3",
        model: "gemini-4-neon",
      }),
    ).toBe("antigravity");
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "work-remote",
        model: "gemini-4-neon",
      }),
    ).toBe("antigravity");
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "work-remote",
        providerName: "Claude",
      }),
    ).toBe("claudeAgent");
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "work-remote",
        providerName: "Antigravity 3",
      }),
    ).toBe("antigravity");
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "work-remote",
        providerName: "Claude Cloud",
      }),
    ).toBe("claudeCloud");
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "work-remote",
        providerName: "Devin Cloud",
      }),
    ).toBe("devinCloud");
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "work-remote",
        providerName: "Muse Code",
      }),
    ).toBe("muse");
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "cursor-2",
        model: "claude-opus-5-5",
      }),
    ).toBeNull();
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "gemini-cli-2",
        model: "gemini-4-neon",
      }),
    ).toBeNull();
    expect(
      resolveFallbackProviderDriver({
        providerInstanceId: "work-remote",
        model: "unknown-model",
      }),
    ).toBeNull();
  });
});

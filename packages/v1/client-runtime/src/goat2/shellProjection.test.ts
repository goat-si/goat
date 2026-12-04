import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";
import * as DateTime from "effect/DateTime";
import { OrchestrationV2ShellSnapshot, OrchestrationV2ShellStreamItem } from "@goat/contracts";
import type { DecisionItem, Project, ThreadCard } from "@goat2/contracts-rs";
import { hasUnseenCompletion, isThreadWoke } from "../state/threadListPriority.ts";
import { presentThreadShell } from "../state/models.ts";
import { threadWokeAt } from "../state/threadSettled.ts";
import { EnvironmentId } from "@goat/contracts";
import { applyCardChanged, applyCardRemoved, isGoat2FolderProjectId, projectShellSnapshot, STAND_IN_FIELDS } from "./shellProjection.ts";

const at = "2026-11-01T00:00:00Z";
const later = "2026-11-02T00:00:00Z";
const card = (id: string, changes: Partial<ThreadCard> = {}): ThreadCard => ({
  id, kind: "human", title: id, projectId: null, botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/work/repo" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "answer", children: { total: 0, running: 0, needsYou: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: at, epoch: "epoch", appliedSeq: 7, cardSeq: 1, ...changes,
} as ThreadCard);
const decision = (threadId: string): DecisionItem => ({ status: "open", dock: { threadId, requestId: "request" }, createdAt: later } as unknown as DecisionItem);
const valid = (snapshot: ReturnType<typeof projectShellSnapshot>) => {
  const encoded = Schema.encodeSync(OrchestrationV2ShellSnapshot)(snapshot);
  expect(Schema.decodeUnknownSync(OrchestrationV2ShellSnapshot)(encoded)).toEqual(snapshot);
};
const iso = (date: DateTime.Utc | null | undefined) => date ? DateTime.formatIso(date) : null;

describe("GOAT 2 shell projection", () => {
  it("projects real and folder projects, card fields, lineage and local sequence", () => {
    const project = { id: "real", title: "Real", workspaceRoot: "/real", defaultModelSelection: { instanceId: "codex", model: "m", options: null }, scripts: [], createdAt: at, updatedAt: at, deletedAt: null } as Project;
    const cards = [card("root", { projectId: "real", unread: true, pinnedAt: at, pinOrderKey: "x", latestAnswerExcerpt: "x".repeat(200), activeRunId: "run", activeRunStartedAt: at, latestRunCompletedAt: later, status: "running" }),
      card("child", { parent: { threadId: "root", byItemId: "item" }, updatedAt: later }),
      card("fork", { forkedFrom: { threadId: "child", seq: 3, runId: "run" }, archivedAt: later }),
      card("none", { engine: { ...card("x").engine, cwd: "" } }),
      card("remote", { machine: { nodeId: "remote" } as NonNullable<ThreadCard["machine"]>, cardSeq: 999 })];
    const snap = projectShellSnapshot(cards, [project, { ...project, id: "deleted", deletedAt: later }], "host");
    valid(snap);
    expect(snap.schemaVersion).toBe(2);
    expect(snap.snapshotSequence).toBe(1);
    expect(snap.projects.map((p) => p.id)).toEqual(["real", "goat2-folder:", "goat2-folder:/work/repo"]);
    expect(snap.projects[1]).toMatchObject({ title: "No folder", workspaceRoot: "/" });
    expect(snap.projects[2]).toMatchObject({ title: "repo", createdAt: at, updatedAt: later });
    expect(isGoat2FolderProjectId(snap.projects[2]!.id)).toBe(true);
    expect(isGoat2FolderProjectId("real")).toBe(false);
    const root = snap.threads.find((t) => t.id === "root")!;
    expect(root).toMatchObject({ status: "running", activeRunId: "run", itemCount: 7, visibleItemCount: 0, pinnedAt: expect.anything(), pinOrderKey: "x", markedUnreadCompletionAt: expect.anything() });
    expect(root.latestAnswerExcerpt).toHaveLength(160);
    expect(hasUnseenCompletion({ notificationCompletedAt: iso(root.notificationCompletedAt), markedUnreadCompletionAt: iso(root.markedUnreadCompletionAt), lastVisitedAt: iso(root.lastVisitedAt) })).toBe(true);
    const read = snap.threads.find((t) => t.id === "child")!;
    expect(hasUnseenCompletion({ notificationCompletedAt: iso(read.notificationCompletedAt), markedUnreadCompletionAt: iso(read.markedUnreadCompletionAt), lastVisitedAt: iso(read.lastVisitedAt) })).toBe(false);
    expect(iso(root.activityRunStartedAt)).toBe("2026-11-01T00:00:00.000Z");
    expect(snap.threads.find((t) => t.id === "child")?.lineage).toMatchObject({ parentThreadId: "root", rootThreadId: "root", relationshipToParent: "subagent" });
    expect(snap.archivedThreads[0]).toMatchObject({ id: "fork", forkedFrom: { type: "run", threadId: "child", runId: "run" }, lineage: { rootThreadId: "root", relationshipToParent: "fork" } });
    expect(STAND_IN_FIELDS).toContain("createdAt");
    expect(projectShellSnapshot([...cards].reverse(), [project], "host").projects.map((p) => p.id)).toEqual(snap.projects.map((p) => p.id));
  });
  it("carries the run's wait on its model, never for a fenced card", () => {
    const providerWait = {
      state: "retrying", runId: "run", since: at, nextRetryAt: later, givesUpAt: later,
      failure: { class: "transport_error", message: "stream disconnected", code: null, retryable: true },
      retry: { attempt: 2, maxAttempts: 5, retryDelayMs: 2000 },
    } as NonNullable<ThreadCard["providerWait"]>;
    const snap = projectShellSnapshot([
      card("waiting", { status: "running", activeRunId: "run", providerWait }),
      card("fenced", { status: "running", activeRunId: "run", providerWait, fenced: { at, reason: "log_write_failed" } as NonNullable<ThreadCard["fenced"]> }),
      card("plain"),
    ], [], "host");
    valid(snap);
    expect(snap.threads.find((t) => t.id === "waiting")?.providerWait).toEqual({
      state: "retrying", runId: "run", since: at, nextRetryAt: later, givesUpAt: later,
      failure: { class: "transport_error", message: "stream disconnected" },
      retry: { attempt: 2, maxAttempts: 5, retryDelayMs: 2000 },
    });
    expect(snap.threads.find((t) => t.id === "fenced")?.providerWait).toBeUndefined();
    expect(snap.threads.find((t) => t.id === "plain")?.providerWait).toBeUndefined();
  });
  it("maps statuses and only exposes actionable request ids", () => {
    const kinds = ["approval", "question", "signin", "resend", "decision", "other"];
    const cards = kinds.map((kind) => card(kind, { status: "needs_you", needsYou: { kind, summary: "ask" }, needsYouAt: at }));
    cards.push(card("missing", { status: "needs_you", needsYou: { kind: "question", summary: "ask" } }), card("fenced", { status: "running", activeRunId: "run", fenced: { at, reason: "write_failed" } as NonNullable<ThreadCard["fenced"]> }), card("future", { status: "future" as ThreadCard["status"] }));
    const snap = projectShellSnapshot(cards, [], "host", kinds.map(decision));
    valid(snap);
    expect(snap.threads.slice(0, 5).map((t) => t.pendingRuntimeRequest?.kind)).toEqual(["permission", "user_input", "auth_refresh", "user_input", "user_input"]);
    expect(snap.threads[0]?.pendingRuntimeRequest?.id).toBe("request");
    expect(iso(snap.threads[0]?.pendingRuntimeRequest?.createdAt)).toBe("2026-11-01T00:00:00.000Z");
    expect(snap.threads[5]?.pendingRuntimeRequest).toBeNull();
    expect(snap.threads[6]?.pendingRuntimeRequest).toBeNull();
    expect(snap.threads[7]).toMatchObject({ status: "interrupted", activeRunId: null });
    expect(snap.threads[8]?.status).toBe("idle");
    for (const [source, target] of [["idle", "idle"], ["queued", "queued"], ["running", "running"], ["failed", "failed"]] as const) expect(projectShellSnapshot([card(source, { status: source })], [], "host").threads[0]?.status).toBe(target);
  });
  it("prefers optional dates, forwards workspace metadata, and emits stream items", () => {
    const c = { ...card("one", { archivedAt: later, cardSeq: 4, sideChatOf: "main", workspace: { branch: "branch", worktreePath: "/tmp/work" } as NonNullable<ThreadCard["workspace"]>, snoozedAt: at, settledAt: later }), createdAt: at, latestUserMessageAt: later };
    const updated = applyCardChanged(c)!;
    const removed = applyCardRemoved(c, 5)!;
    for (const item of [updated, removed]) expect(Schema.decodeUnknownSync(OrchestrationV2ShellStreamItem)(Schema.encodeSync(OrchestrationV2ShellStreamItem)(item))).toEqual(item);
    expect(updated).toMatchObject({ kind: "thread.updated", location: "archive", sequence: 4, thread: { branch: "branch", worktreePath: "/tmp/work", sideChatOf: "main" } });
    if (updated.kind === "thread.updated") { expect(iso(updated.thread.createdAt)).toBe("2026-11-01T00:00:00.000Z"); expect(iso(updated.thread.latestUserMessageAt)).toBe("2026-11-02T00:00:00.000Z"); }
    expect(removed).toMatchObject({ kind: "thread.removed", location: "archive", threadId: "one", sequence: 5 });
    expect(applyCardRemoved(card("active"))).toMatchObject({ location: "active" });
    // An off-contract null (C5-34 makes the field absent-only) is still tolerated.
    const absent = { ...card("null", { lastActivityAt: later }), latestUserMessageAt: null } as unknown as ThreadCard;
    expect(projectShellSnapshot([absent], [], "host").threads[0]?.latestUserMessageAt).toBeNull();
  });
  it("projects card pull requests, watch monitor tasks, and latestRunBackgroundWake", () => {
    const cards: ThreadCard[] = [
      card("pr-active", {
        pullRequests: [
          {
            host: " github.com ",
            repository: " acme/app ",
            number: 42,
            url: " https://github.com/acme/app/pull/42 ",
            title: "Add PR cards",
            state: "open",
            isDraft: true,
            headBranch: "feat/pr-cards",
            baseBranch: "main",
            reviewDecision: "approved",
            checksState: "passing",
            mergeability: "mergeable",
            updatedAt: later,
            linkedAt: at,
            watching: true,
            watchStartedAt: at,
            watchHolding: true,
          },
          {
            host: "gitlab.com",
            repository: "acme/lib",
            number: 7,
            url: "https://gitlab.com/acme/lib/-/merge_requests/7",
            title: "  ",
            state: "future_state",
            isDraft: false,
            headBranch: "",
            baseBranch: "",
            reviewDecision: "future_review",
            checksState: "future_checks",
            mergeability: "conflicting",
            updatedAt: "not-a-date",
            watching: true,
            watchHolding: false,
          },
          {
            host: "",
            repository: "acme/invalid",
            number: 0,
            url: "not-trimmed",
            title: "Skipped",
            state: "open",
            isDraft: false,
            headBranch: "a",
            baseBranch: "b",
            updatedAt: later,
          },
        ],
      }),
      card("pr-merged-wake", {
        backgroundWake: true,
        pullRequests: [
          {
            host: "github.com",
            repository: "acme/app",
            number: 99,
            url: "https://github.com/acme/app/pull/99",
            title: "Merged PR",
            state: "merged",
            isDraft: false,
            headBranch: "feat/merged",
            baseBranch: "main",
            updatedAt: later,
            mergedAt: later,
            closedAt: later,
            watching: true,
            watchStartedAt: at,
            watchHolding: true,
          },
        ],
      }),
      card("pr-running", {
        status: "running",
        activeRunId: "run-1",
        pullRequests: [
          {
            host: "github.com",
            repository: "acme/app",
            number: 55,
            url: "https://github.com/acme/app/pull/55",
            title: "Running PR",
            state: "open",
            isDraft: false,
            headBranch: "feat/running",
            baseBranch: "main",
            updatedAt: later,
            watching: true,
            watchStartedAt: at,
            watchHolding: true,
          },
        ],
      }),
      card("pr-fenced", {
        fenced: { at, reason: "write_failed" } as NonNullable<ThreadCard["fenced"]>,
        pullRequests: [
          {
            host: "github.com",
            repository: "acme/app",
            number: 56,
            url: "https://github.com/acme/app/pull/56",
            title: "Fenced PR",
            state: "open",
            isDraft: false,
            headBranch: "feat/fenced",
            baseBranch: "main",
            updatedAt: later,
            watching: true,
            watchStartedAt: at,
            watchHolding: true,
          },
        ],
      }),
    ];

    const snap = projectShellSnapshot(cards, [], "host");
    valid(snap);

    const active = snap.threads.find((t) => t.id === "pr-active")!;
    expect(active.latestRunBackgroundWake).toBeUndefined();
    expect(active.pullRequests).toHaveLength(2);
    expect(active.pullRequests?.[0]).toMatchObject({
      host: "github.com",
      repository: "acme/app",
      number: 42,
      url: "https://github.com/acme/app/pull/42",
      source: "manual",
      snapshot: {
        state: "open",
        title: "Add PR cards",
        headBranch: "feat/pr-cards",
        baseBranch: "main",
        isDraft: true,
        reviewDecision: "approved",
        checksState: "passing",
        mergeability: "mergeable",
        mergedAt: null,
        closedAt: null,
      },
      stack: null,
      watch: {
        conflicting: false,
        checksPending: true,
        failedChecks: [],
        passed: false,
        passedChecks: [],
        remarkIds: [],
        wakes: 0,
      },
    });
    expect(active.pullRequests?.[1]).toMatchObject({
      host: "gitlab.com",
      repository: "acme/lib",
      number: 7,
      url: "https://gitlab.com/acme/lib/-/merge_requests/7",
      source: "manual",
      snapshot: null,
      stack: null,
      watch: {
        conflicting: true,
        checksPending: false,
      },
    });
    expect(active.pendingBackgroundTasks).toEqual([
      {
        taskId: "pull-request-watch:github.com/acme/app#42",
        kind: "monitor",
        description: "Watching pull request #42",
        startedAt: at,
        awaited: true,
      },
      {
        taskId: "pull-request-watch:gitlab.com/acme/lib#7",
        kind: "monitor",
        description: "Watching pull request #7",
      },
    ]);

    const mergedWake = snap.threads.find((t) => t.id === "pr-merged-wake")!;
    expect(mergedWake.latestRunBackgroundWake).toBe(true);
    expect(mergedWake.pullRequests?.[0]?.snapshot?.state).toBe("merged");
    expect(mergedWake.pendingBackgroundTasks).toEqual([]);

    expect(snap.threads.find((t) => t.id === "pr-running")?.pendingBackgroundTasks).toEqual([]);
    expect(snap.threads.find((t) => t.id === "pr-fenced")?.pendingBackgroundTasks).toEqual([]);
  });

  it("projects host-authoritative wokeAt while ignoring manual unsnooze or host-dismissed wakes", () => {
    const wokeAt = "2026-11-01T12:00:00.000Z";
    const afterWake = "2026-11-01T12:05:00.000Z";
    const snap = projectShellSnapshot(
      [
        // Host timer wake with unread=false: wokeAt is set -> Woke active.
        card("timer-woke", {
          snoozedUntil: null,
          snoozedAt: null,
          lastSnoozeWakeAt: wokeAt,
          wokeAt,
          updatedAt: afterWake,
          unread: false,
        }),
        // Host timer wake with unread=true: both Woke and unread active.
        card("timer-woke-unread", {
          snoozedUntil: null,
          snoozedAt: null,
          lastSnoozeWakeAt: wokeAt,
          wokeAt,
          updatedAt: afterWake,
          unread: true,
        }),
        // Expired snooze before host timer retired it, with unread=true updating later: Woke stays active.
        card("expired-unread", {
          snoozedAt: at,
          snoozedUntil: wokeAt,
          updatedAt: afterWake,
          unread: true,
        }),
        // Manual unsnooze or already-dismissed wake: lastSnoozeWakeAt set, host wokeAt omitted -> NOT Woke.
        card("manual-unsnooze", {
          snoozedUntil: null,
          snoozedAt: null,
          lastSnoozeWakeAt: wokeAt,
          updatedAt: afterWake,
          unread: false,
        }),
        card("manual-unsnooze-unread", {
          snoozedUntil: null,
          snoozedAt: null,
          lastSnoozeWakeAt: wokeAt,
          updatedAt: afterWake,
          unread: true,
        }),
      ],
      [],
      "host",
    );
    valid(snap);
    const byId = new Map<string, ReturnType<typeof presentThreadShell>>(
      snap.threads.map((t) => [t.id, presentThreadShell(EnvironmentId.make("host"), t)]),
    );
    const wokeOf = (id: string) => {
      const shell = byId.get(id)!;
      const candidate = threadWokeAt(shell, { now: afterWake });
      return isThreadWoke(candidate, shell.lastVisitedAt ?? undefined) ? candidate : null;
    };
    expect(wokeOf("timer-woke")).toBe(wokeAt);
    expect(wokeOf("timer-woke-unread")).toBe(wokeAt);
    expect(wokeOf("expired-unread")).toBe(wokeAt);
    expect(wokeOf("manual-unsnooze")).toBeNull();
    expect(wokeOf("manual-unsnooze-unread")).toBeNull();
  });
});

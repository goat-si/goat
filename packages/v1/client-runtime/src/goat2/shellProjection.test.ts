import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";
import * as DateTime from "effect/DateTime";
import { OrchestrationV2ShellSnapshot, OrchestrationV2ShellStreamItem, OrchestrationV2ThreadShellJson } from "@goat/contracts";
import type { DecisionItem, Project, ThreadCard } from "@goat2/contracts-rs";
import { presentThreadShell } from "../state/models.ts";
import { hasUnseenCompletion } from "../state/threadListPriority.ts";
import { threadWokeAt } from "../state/threadSettled.ts";
import { applyCardChanged, applyCardRemoved, isGoat2FolderProjectId, projectShellSnapshot, projectThreadShell, STAND_IN_FIELDS } from "./shellProjection.ts";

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
    expect(snap.threads.slice(0, 5).map((t) => t.pendingRuntimeRequest?.kind)).toEqual(["permission", "user_input", "auth_refresh", undefined, "user_input"]);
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

  it("preserves snooze wakes across unread updates and host timer retirement", () => {
    const snoozedAt = "2026-12-03T11:30:00.000Z";
    const wokeAt = "2026-12-03T12:00:00.000Z";
    const afterWake = "2026-12-03T12:02:00.000Z";
    const now = "2026-12-03T12:05:00.000Z";

    // 1. Expired snoozedUntil before timer runs, updatedAt < snoozedUntil.
    const expiredCard = card("expired-read", {
      snoozedAt,
      snoozedUntil: wokeAt,
      updatedAt: "2026-12-03T11:45:00.000Z",
      lastActivityAt: "2026-12-03T11:45:00.000Z",
      unread: false,
    });
    const expiredShell = presentThreadShell("host" as never, projectThreadShell(expiredCard, new Map(), [])!);
    expect(threadWokeAt(expiredShell, { now })).toBe(wokeAt);
    expect(Date.parse(expiredShell.lastVisitedAt!)).toBeLessThan(Date.parse(wokeAt));

    // 2. Expired snoozedUntil with unread: true and updatedAt >= snoozedUntil keeps visit < wokeAt.
    const unreadAfterWakeCard = card("expired-unread", {
      snoozedAt,
      snoozedUntil: wokeAt,
      updatedAt: afterWake,
      lastActivityAt: afterWake,
      unread: true,
    });
    const unreadAfterWakeShell = presentThreadShell(
      "host" as never,
      projectThreadShell(unreadAfterWakeCard, new Map(), [])!,
    );
    expect(threadWokeAt(unreadAfterWakeShell, { now })).toBe(wokeAt);
    expect(Date.parse(unreadAfterWakeShell.lastVisitedAt!)).toBeLessThan(Date.parse(wokeAt));
    expect(Date.parse(unreadAfterWakeShell.lastVisitedAt!)).toBeLessThan(Date.parse(afterWake));

    // 3. Host timer retired snooze: snoozedUntil=null, lastSnoozeWakeAt=wokeAt, updatedAt>=wokeAt, unread=false.
    const timerWokenWire = projectThreadShell(
      card("timer-woken", {
        snoozedAt: null,
        snoozedUntil: null,
        lastSnoozeWakeAt: wokeAt,
        updatedAt: "2026-12-03T12:00:00.050Z",
        lastActivityAt: "2026-12-03T11:45:00.000Z",
        unread: false,
      }),
      new Map(),
      [],
    )!;
    const roundTripped = Schema.decodeUnknownSync(OrchestrationV2ThreadShellJson)(
      Schema.encodeSync(OrchestrationV2ThreadShellJson)(timerWokenWire),
    );
    expect(iso(roundTripped.lastSnoozeWakeAt)).toBe(wokeAt);
    const timerWokenShell = presentThreadShell("host" as never, roundTripped);
    expect(timerWokenShell.lastSnoozeWakeAt).toBe(wokeAt);
    expect(threadWokeAt(timerWokenShell, { now })).toBe(wokeAt);
    expect(Date.parse(timerWokenShell.lastVisitedAt!)).toBeLessThan(Date.parse(wokeAt));

    // 4. Pin waking a snooze, post-wake read activity, and re-snoozing do not surface a stale wake.
    const pinnedWakeShell = presentThreadShell(
      "host" as never,
      projectThreadShell(
        card("pin-wake", {
          pinnedAt: afterWake,
          lastSnoozeWakeAt: afterWake,
          updatedAt: afterWake,
          unread: false,
        }),
        new Map(),
        [],
      )!,
    );
    expect(threadWokeAt(pinnedWakeShell, { now })).toBeNull();

    const postWakeActivityShell = presentThreadShell(
      "host" as never,
      projectThreadShell(
        card("post-wake-read", {
          lastSnoozeWakeAt: wokeAt,
          lastActivityAt: afterWake,
          updatedAt: afterWake,
          unread: false,
        }),
        new Map(),
        [],
      )!,
    );
    expect(Date.parse(postWakeActivityShell.lastVisitedAt!)).toBeGreaterThanOrEqual(Date.parse(wokeAt));

    const resnoozedShell = presentThreadShell(
      "host" as never,
      projectThreadShell(
        card("resnoozed", {
          lastSnoozeWakeAt: wokeAt,
          snoozedAt: afterWake,
          snoozedUntil: "2026-12-03T12:30:00.000Z",
          updatedAt: afterWake,
          unread: false,
        }),
        new Map(),
        [],
      )!,
    );
    expect(threadWokeAt(resnoozedShell, { now })).toBeNull();

    // 5. Manual unsnooze of an already-unread thread keeps unread completion without surfacing Woke.
    const manualUnsnoozeUnread = presentThreadShell(
      "host" as never,
      projectThreadShell(
        card("manual-unsnooze-unread", {
          appliedSeq: 4,
          lastSnoozeWakeAt: afterWake,
          updatedAt: afterWake,
          unread: true,
        }),
        new Map(),
        [],
        undefined,
        {
          seq: 3,
          visitedAt: null,
          wokeAt: null,
          suppressCurrentWake: { afterSeq: 3, previousWakeAt: null },
        },
      )!,
    );
    expect(manualUnsnoozeUnread.lastSnoozeWakeAt).toBeNull();
    expect(threadWokeAt(manualUnsnoozeUnread, { now })).toBeNull();
    expect(manualUnsnoozeUnread.markedUnreadCompletionAt).toBe(afterWake);
  });
});

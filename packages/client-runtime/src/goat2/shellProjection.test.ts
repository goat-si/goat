import { describe, expect, it } from "@effect/vitest";
import { vi } from "vite-plus/test";
import * as Schema from "effect/Schema";
import * as DateTime from "effect/DateTime";
import { EnvironmentId, OrchestrationV2ShellSnapshot, OrchestrationV2ShellStreamItem } from "@goat2/contracts";
import type { DecisionItem, Project, ThreadCard } from "@goat2/contracts-rs";
import { hasUnseenCompletion, isThreadWoke } from "../state/threadListPriority.ts";
import { presentThreadShell, scopeProject } from "../state/models.ts";
import { threadWokeAt } from "../state/threadSettled.ts";
import { applyCardChanged, applyCardRemoved, isGoat2FolderProjectId, projectShellSnapshot, realProjectShells, STAND_IN_FIELDS } from "./shellProjection.ts";

const schemaSpy = vi.hoisted(() => ({
  syncCompileCount: 0,
  threadShellDecodeCalls: 0,
}));
vi.mock("effect/Schema", async (importOriginal) => {
  const actual = await importOriginal<typeof import("effect/Schema")>();
  return {
    ...actual,
    decodeUnknownSync: ((...args: Parameters<typeof actual.decodeUnknownSync>) => {
      schemaSpy.syncCompileCount += 1;
      const fn = actual.decodeUnknownSync(...args);
      return ((input: unknown, overrideOptions?: unknown) => {
        if (
          typeof input === "object" &&
          input !== null &&
          "latestAnswerExcerpt" in input &&
          "pendingBackgroundTasks" in input
        ) {
          schemaSpy.threadShellDecodeCalls += 1;
        }
        return (fn as (value: unknown, options?: unknown) => unknown)(input, overrideOptions);
      }) as typeof fn;
    }) as typeof actual.decodeUnknownSync,
  };
});
const planSwitch = vi.hoisted(() => ({ on: false }));
vi.mock("@goat2/client/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return planSwitch.on;
  },
}));const at = "2026-11-01T00:00:00Z";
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
  it("presents plain card text to mobile without changing the host card", () => {
    const raw = "**머지** [PR](https://example.com) `goat_thread_send`";
    const source = card("child", { latestAnswerExcerpt: raw });
    const snapshot = projectShellSnapshot([source], [], "host");
    valid(snapshot);
    expect(presentThreadShell(EnvironmentId.make("env"), snapshot.threads[0]!).source.latestAnswerExcerpt)
      .toBe("머지 PR goat_thread_send");
    expect(source.latestAnswerExcerpt).toBe(raw);
  });
  it("carries GOAT 2 bot identity into the presented source", () => {
    const cards = [card("thr_abc123", { kind: "bot", botId: "main" }), card("thr_def456", { kind: "bot", botId: "member" })];
    const snapshot = projectShellSnapshot(cards, [], "host");
    valid(snapshot);
    for (const [index, shell] of snapshot.threads.entries()) {
      expect(presentThreadShell(EnvironmentId.make("env"), shell).source).toMatchObject({ botSession: true, botId: cards[index]!.botId });
    }
  });
  describe("cards without a project (goat2_worktree_projects)", () => {
    const main = "/home/ubuntu/Developer/goat2";
    const repo = { repositoryKey: "github.com/goat-si/goat" };
    const inCheckout = (id: string, cwd: string, mainRoot: string | null, changes: Partial<ThreadCard> = {}) =>
      card(id, {
        engine: { ...card("x").engine, cwd },
        ...(mainRoot === null ? { checkout: {} } : { checkout: { mainRoot }, ...repo }),
        ...changes,
      } as Partial<ThreadCard>);
    const fleet = [
      inCheckout("lane", main, main, {
        workspace: { root: main, worktreePath: "/home/ubuntu/.goat2/worktrees/goat2/goat2_w3_cua_perf_recla-f81377ba265f611b", mode: "worktree", managed: true, preparation: null },
      } as Partial<ThreadCard>),
      inCheckout("sub", "/home/ubuntu/.goat2/worktrees/goat2/goat2_w3_cua_perf_recla-f81377ba265f611b", main),
      inCheckout("nested", "/home/ubuntu/.goat2/worktrees/goat2_pr_host_methods-dd2b66e99e26503b/goat-b1ec2e04-410491561dc6e598", main),
      inCheckout("handmade", "/home/ubuntu/Developer/goat2_pen_device_refuse", main),
      inCheckout("home", "/home/ubuntu", null),
      // A card from a host that does not report its checkout: a home folder is still No project.
      card("old-host-home", { engine: { ...card("x").engine, cwd: "/Users/jun" } }),
    ];

    it("uses the managed repository name without rewriting folder identity or workspaceRoot", () => {
      const cwd = "C:\\Users\\dev\\.goat2\\worktrees\\goat2\\goat-1234567890abcdef";
      const snap = projectShellSnapshot([card("old", { engine: { ...card("old").engine, cwd } })], [], "host");
      valid(snap);
      const raw = snap.projects[0]!;
      expect(raw).toMatchObject({ id: "goat2-folder:" + cwd, title: "goat-1234567890abcdef", workspaceRoot: cwd });
      expect(scopeProject(EnvironmentId.make("host"), raw).title).toBe("goat2");
    });

    it("presents the same registered name in snapshots and live updates without changing the stored title", () => {
      const title = "38ad751d-d84f-a82d-eac1-d8c789da2d91";
      const workspaceRoot = "/home/dev/.goat2/worktrees/goat2/" + title;
      const project = { id: "registered", title, workspaceRoot, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null } as Project;
      const snapshot = projectShellSnapshot([], [project], "host");
      for (const raw of [snapshot.projects[0]!, realProjectShells([project])[0]!]) {
        expect(raw.title).toBe(title);
        expect(scopeProject(EnvironmentId.make("host"), raw)).toMatchObject({ title: "goat2", workspaceRoot });
      }
    });

    it("files linked worktrees under their main checkout and folders outside any repository under No project", () => {
      const snap = projectShellSnapshot(fleet, [], "host");
      valid(snap);
      expect(snap.projects.map((p) => [p.id, p.title, p.workspaceRoot])).toEqual([
        [`goat2-folder:${main}`, "goat2", main],
        ["goat2-folder:~", "No project", "~"],
      ]);
      expect(snap.projects[0]!.repositoryIdentity).toMatchObject({ canonicalKey: repo.repositoryKey, rootPath: main, name: "goat" });
      expect(snap.projects[1]!.repositoryIdentity ?? null).toBeNull();
      const projectOf = Object.fromEntries(snap.threads.map((t) => [t.id, t.projectId]));
      expect(projectOf).toEqual({
        lane: `goat2-folder:${main}`,
        sub: `goat2-folder:${main}`,
        nested: `goat2-folder:${main}`,
        handmade: `goat2-folder:${main}`,
        home: "goat2-folder:~",
        "old-host-home": "goat2-folder:~",
      });
    });

    it("files them under the host project that holds the main checkout, leaving no folder project for it", () => {
      const project = { id: "p-goat2", title: "goat2", workspaceRoot: main, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null } as unknown as Project;
      const snap = projectShellSnapshot(fleet, [project], "host");
      valid(snap);
      expect(snap.projects.map((p) => p.id)).toEqual(["p-goat2", "goat2-folder:~"]);
      const projectOf = Object.fromEntries(snap.threads.map((t) => [t.id, t.projectId]));
      expect([projectOf.lane, projectOf.sub, projectOf.nested, projectOf.handmade]).toEqual(["p-goat2", "p-goat2", "p-goat2", "p-goat2"]);
      expect(projectOf.home).toBe("goat2-folder:~");
    });
  });
  it("projects goal changes into the phone thread shell", () => {
    const goal = { objective: "Ship", status: "paused" as const, tokensUsed: 12, tokenBudget: null, timeUsedSeconds: 2 };
    const withGoal = card("goal", { goal });
    const shell = projectShellSnapshot([withGoal], [], "host").threads[0]!;
    expect(presentThreadShell(EnvironmentId.make("host"), shell).goal).toEqual(goal);
    const update = applyCardChanged(card("goal", { cardSeq: 2, goal: { ...goal, status: "active" } }))!;
    expect(update.kind === "thread.updated" && update.thread.goal?.status).toBe("active");
    const cleared = applyCardChanged(card("goal", { cardSeq: 3 }))!;
    expect(cleared.kind === "thread.updated" && (cleared.thread.goal ?? null)).toBeNull();
    const future = projectShellSnapshot([card("future", { goal: { ...goal, status: "future_status" } })], [], "host");
    expect(future.threads).toHaveLength(1);
    expect(future.threads[0]?.goal).toBeNull();
  });
  it("passes a bot's work kind through unchanged and leaves it absent when the card has none", () => {
    const kinds = { coding: "coding", general: "general", newer: "review" } as const;
    const cards = [
      ...Object.entries(kinds).map(([id, botWorkKind]) => card(id, { botWorkKind, status: "running", activeRunId: "run" })),
      card("absent"),
      // A malformed kind from a broken peer drops the kind, never the thread.
      card("malformed", { botWorkKind: 7 as unknown as NonNullable<ThreadCard["botWorkKind"]> }),
    ];
    const snap = projectShellSnapshot(cards, [], "host");
    valid(snap);
    const kindOf = (id: string) => snap.threads.find((t) => t.id === id);
    expect(kindOf("coding")).toMatchObject({ botWorkKind: "coding", activeRunId: "run" });
    expect(kindOf("general")?.botWorkKind).toBe("general");
    expect(kindOf("newer")?.botWorkKind).toBe("review");
    expect(kindOf("absent")).toBeDefined();
    expect(kindOf("absent")).not.toHaveProperty("botWorkKind");
    expect(kindOf("malformed")).toBeDefined();
    expect(kindOf("malformed")).not.toHaveProperty("botWorkKind");
    // Live updates carry it the same way, and the client shell keeps it on its source.
    const changed = applyCardChanged(card("live", { botWorkKind: "coding", activeRunId: "run", status: "running" }));
    if (changed?.kind !== "thread.updated") throw new Error("expected thread.updated");
    expect(changed.thread.botWorkKind).toBe("coding");
    expect(presentThreadShell(EnvironmentId.make("env"), changed.thread).source.botWorkKind).toBe("coding");
  });
  it("keeps the kind on coding a bot started as its session's child (thread.start)", () => {
    const session = card("goat-bot-session:conversation", { botId: "bot" });
    const child = card("bot-child", {
      botId: "bot", botWorkKind: "coding", status: "running", activeRunId: "run",
      parent: { threadId: session.id, byItemId: "item" },
    });
    const snap = projectShellSnapshot([session, child], [], "host");
    valid(snap);
    expect(snap.threads.find((t) => t.id === "bot-child")).toMatchObject({
      botWorkKind: "coding", activeRunId: "run",
      lineage: { parentThreadId: session.id, relationshipToParent: "subagent" },
    });
  });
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
    expect(snap.projects.map((p) => p.id)).toEqual(["real", "goat2-folder:/work/repo", "goat2-folder:~"]);
    expect(snap.projects[1]).toMatchObject({ title: "repo", createdAt: at, updatedAt: later });
    // A card in no folder sits in GOAT 1's Scratch project, "No project" (folderPlacement.ts).
    expect(snap.projects[2]).toMatchObject({ title: "No project", workspaceRoot: "~" });
    expect(isGoat2FolderProjectId(snap.projects[1]!.id)).toBe(true);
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

// Plan mode switch (owner 2026-12-05): off, a thread saved in Plan shows as default, as goat2-host serves and runs it.
describe("Plan mode switch", () => {
  it("projects a card saved in Plan as default while Plan is off", () => {
    planSwitch.on = false;
    const result = projectShellSnapshot([card("plan", { interactionMode: "plan" }), card("old")], [], "host");
    expect(result.threads.map((thread) => thread.interactionMode)).toEqual(["default", "default"]);
  });
  it("shows the served Plan mode and defaults old cards while Plan is on", () => {
    planSwitch.on = true;
    try {
      const result = projectShellSnapshot([card("plan", { interactionMode: "plan" }), card("old")], [], "host");
      expect(result.threads.map((thread) => thread.interactionMode)).toEqual(["plan", "default"]);
      const changed = applyCardChanged(card("plan", { cardSeq: 2, interactionMode: "default" }));
      expect(changed?.kind === "thread.updated" && changed.thread.interactionMode).toBe("default");
    } finally {
      planSwitch.on = false;
    }
  });
});

describe("shellProjection hoisted single-pass decoding", () => {
  it("hoists all Schema.decodeUnknownSync decoders to module scope and decodes each valid card once", () => {
    const project = {
      id: "real-1",
      title: "Real",
      workspaceRoot: "/real",
      defaultModelSelection: null,
      scripts: [],
      createdAt: at,
      updatedAt: at,
      deletedAt: null,
    } as Project;
    let excerptReadsA = 0;
    let excerptReadsB = 0;
    const baseA = card("a", { projectId: "real-1", latestAnswerExcerpt: "alpha" });
    const baseB = card("b", { latestAnswerExcerpt: "beta" });
    const trackedA: ThreadCard = {
      ...baseA,
      get latestAnswerExcerpt() {
        excerptReadsA += 1;
        return "alpha";
      },
    };
    const trackedB: ThreadCard = {
      ...baseB,
      get latestAnswerExcerpt() {
        excerptReadsB += 1;
        return "beta";
      },
    };

    const compilesBefore = schemaSpy.syncCompileCount;
    const decodesBefore = schemaSpy.threadShellDecodeCalls;

    const snap = projectShellSnapshot([trackedA, trackedB], [project], "host");
    const snapDecodes = schemaSpy.threadShellDecodeCalls - decodesBefore;
    const changed = applyCardChanged(baseA, [baseA, baseB]);
    const removed = applyCardRemoved(baseA, 2);
    const real = realProjectShells([project]);

    expect(schemaSpy.syncCompileCount - compilesBefore).toBe(0);
    expect(snapDecodes).toBe(2);
    expect(excerptReadsA).toBe(1);
    expect(excerptReadsB).toBe(1);
    expect(snap.threads.map((t) => t.id)).toEqual(["a", "b"]);
    expect(changed?.kind).toBe("thread.updated");
    expect(removed?.kind).toBe("thread.removed");
    expect(real).toHaveLength(1);
  });

  it("drops invalid cards without re-decoding unrelated valid cards while fixing affected lineage/children", () => {
    let unrelatedReads = 0;
    const unrelatedBase = card("unrelated", { latestAnswerExcerpt: "ok" });
    const unrelated: ThreadCard = {
      ...unrelatedBase,
      get latestAnswerExcerpt() {
        unrelatedReads += 1;
        return "ok";
      },
    };
    const grandparent = card("grandparent");
    const invalidParent = card("bad-parent", {
      parent: { threadId: "grandparent", byItemId: "item-gp" },
      updatedAt: "not-a-date",
    });
    const childOfInvalid = card("child-of-bad", {
      parent: { threadId: "bad-parent", byItemId: "item-1" },
    });
    const parentOfInvalidChild = card("parent-ok", { status: "idle" });
    const invalidChild = card("bad-child", {
      parent: { threadId: "parent-ok", byItemId: "item-2" },
      status: "running",
      activeRunId: "run-bad-child",
      updatedAt: "not-a-date",
    });

    const snap = projectShellSnapshot(
      [unrelated, grandparent, invalidParent, childOfInvalid, parentOfInvalidChild, invalidChild],
      [],
      "host",
    );
    expect(snap.threads.map((t) => t.id)).toEqual([
      "unrelated",
      "grandparent",
      "child-of-bad",
      "parent-ok",
    ]);
    expect(unrelatedReads).toBe(1);
    expect(snap.threads.find((t) => t.id === "child-of-bad")?.lineage.rootThreadId).toBe(
      "bad-parent",
    );
    expect(snap.threads.find((t) => t.id === "parent-ok")?.pendingBackgroundTasks).toEqual([]);
  });

  it("keeps local active children ordered before remote active children when remote cards appear first", () => {
    const parent = card("parent", { status: "idle" });
    const remoteChild = card("remote-child", {
      machine: { nodeId: "peer-1", name: "Peer 1" } as NonNullable<ThreadCard["machine"]>,
      launchedBy: { kind: "launch", threadId: "parent", via: "delegate_task", environmentId: "env-local" } as unknown as NonNullable<ThreadCard["launchedBy"]>,
      status: "running",
      activeRunId: "run-r",
    });
    const localChild = card("local-child", {
      parent: { threadId: "parent", byItemId: "item-l" },
      status: "running",
      activeRunId: "run-l",
    });

    const snap = projectShellSnapshot([remoteChild, parent, localChild], [], "env-local", [], "local-node");
    const tasks = snap.threads.find((t) => t.id === "parent")?.pendingBackgroundTasks ?? [];
    expect(tasks.map((t) => t.taskId)).toEqual(["local-child", "goat2-remote:peer-1:remote-child"]);
  });

  it("labels standalone bare-repo bootstrap threads cleanly and merges them into the shared repository group", async () => {
    const { scopeProject } = await import("../state/models.ts");
    const { buildProjectGroups } = await import("../state/projectGrouping.ts");
    const bareRoot = "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git";
    const worktreePath = "/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-135dd0628862eb6b";
    const bareCard = card("bare-lane", {
      projectId: null,
      engine: { ...card("x").engine, cwd: bareRoot },
      workspace: {
        mode: "worktree",
        root: bareRoot,
        worktreePath,
        branch: "fix/bare-repo",
        baseRef: "goat2",
        managed: true,
        preparation: "ready",
      } as NonNullable<ThreadCard["workspace"]>,
      repositoryKey: "github.com/goat-si/goat",
      checkout: { mainRoot: bareRoot },
    });
    const remoteSnap = projectShellSnapshot([bareCard], [], "peer-linux");
    valid(remoteSnap);
    const bareFolderProject = remoteSnap.projects.find((p) => p.workspaceRoot === bareRoot)!;
    expect(bareFolderProject).toBeDefined();
    // Standalone: scopeProject applies projectDisplayTitle -> "goat", never "goat--daba010135ed.git".
    const scopedBare = scopeProject(EnvironmentId.make("peer-linux"), bareFolderProject);
    expect(scopedBare.title).toBe("goat");
    expect(scopedBare.workspaceRoot).toBe(bareRoot);
    const standaloneGroups = buildProjectGroups({
      projects: [scopedBare],
      settings: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} },
    });
    expect(standaloneGroups).toHaveLength(1);
    expect(standaloneGroups[0]?.label).toBe("goat");

    // Combined with a local goat2 checkout sharing github.com/goat-si/goat: folds into ONE group.
    const localProject = {
      id: "proj-local-goat",
      title: "goat2",
      workspaceRoot: "/Users/jun/Developer/goat2",
      repositoryIdentity: {
        canonicalKey: "github.com/goat-si/goat",
        locator: { source: "git-remote", remoteName: "origin", remoteUrl: "https://github.com/goat-si/goat.git" },
        displayName: "goat-si/goat",
        name: "goat",
        rootPath: "/Users/jun/Developer/goat2",
      },
      defaultModelSelection: null,
      scripts: [],
      createdAt: at,
      updatedAt: at,
      deletedAt: null,
    } as unknown as Project;
    const localSnap = projectShellSnapshot([], [localProject], "local-mac");
    const scopedLocal = scopeProject(EnvironmentId.make("local-mac"), localSnap.projects[0]!);
    const mergedGroups = buildProjectGroups({
      projects: [scopedLocal, scopedBare],
      settings: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} },
    });
    expect(mergedGroups).toHaveLength(1);
    expect(mergedGroups[0]?.key).toBe("github.com/goat-si/goat");
    expect(mergedGroups[0]?.members).toHaveLength(2);
    expect(mergedGroups[0]?.label).not.toContain("daba010135ed");
  });
});

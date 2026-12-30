import { describe, expect, it } from "vitest";
import { isSideChatThread } from "@goat2/contracts";
import { demoWorld } from "../host/demoWorld.ts";
import { foldsUnderLauncherRow } from "@goat2/client/runtime/state/launchFold";
import { hasUnseenCompletion, resolveThreadListStatus } from "@goat2/client/runtime/state/threadListPriority";
import { cardEnvironmentId, cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { resolveThreadWorkingStartedAt } from "@goat2/client/runtime/state/models";

const cards = () => Object.fromEntries(Object.values(demoWorld().threads).map((t) => [t.card.id, t.card as unknown as Goat2SidebarCard]));

function shellWith(card: Goat2SidebarCard, others: Record<string, Goat2SidebarCard> = {}) {
  return cardShell(card, { ...others, [card.id]: card })!;
}

function launch(threadId: string, threadTitle: string, environmentId: string | null, environmentLabel: string | null) {
  return { kind: "launch", threadId, environmentId, environmentLabel, threadTitle, via: "thread_launch" };
}

describe("cardShell (GOAT 2 card -> v1 thread shell)", () => {
  it("decodes every demo card with v1's schema", () => {
    const all = cards();
    for (const card of Object.values(all)) expect(cardShell(card, all), card.id).not.toBeNull();
  });
  it("maps needs-you kinds to v1's Approval / Input statuses", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const approval = { ...base, id: "x-approval", status: "needs_you", needsYou: { kind: "approval", summary: "run" } };
    const question = { ...base, id: "x-question", status: "needs_you", needsYou: { kind: "question", summary: "?" } };
    expect(resolveThreadListStatus(cardShell(approval, all)!)).toBe("approval");
    expect(resolveThreadListStatus(cardShell(question, all)!)).toBe("input");
  });
  it("projects local task.create worker subagents without launchedBy, projects thread.launch and remote task.create threads with launchedBy, and shows unread completions", () => {
    const all = cards();
    const parent = Object.values(all).find((c) => c.kind === "user")!;

    // 1. Local task.create worker subagent (user-owned): relationshipToParent = "subagent", no launchedBy, never folds.
    const worker = (id: string, threadId: string, botId: string | null): Goat2SidebarCard =>
      ({ ...parent, id, kind: "worker", botId, parent: { threadId }, pinnedAt: undefined });
    const workerChild = worker("x-worker-child", parent.id, null);
    const workerShell = shellWith(workerChild, all);
    expect(workerShell.lineage.parentThreadId).toBe(parent.id);
    expect(workerShell.lineage.relationshipToParent).toBe("subagent");
    expect(workerShell.lineage.rootThreadId).toBe(parent.id);
    expect(workerShell.source.launchedBy).toBeUndefined();
    expect(workerShell.source.createdBy).toBe("agent");
    expect(workerShell.source.creationSource).toBe("mcp");
    expect(foldsUnderLauncherRow(workerShell)).toBe(false);

    // Even if a local subagent also carries a launchedBy field, parent !== null keeps it strictly on the subagent path.
    const workerWithLauncher: Goat2SidebarCard = {
      ...workerChild,
      id: "x-worker-with-launcher",
      launchedBy: { ...launch(parent.id, parent.title, null, null), via: "delegate_task" },
    };
    const workerWithLauncherShell = shellWith(workerWithLauncher, all);
    expect(workerWithLauncherShell.lineage.relationshipToParent).toBe("subagent");
    expect(workerWithLauncherShell.source.launchedBy).toBeUndefined();
    expect(foldsUnderLauncherRow(workerWithLauncherShell)).toBe(false);

    // 2. Bot-owned worker subagent: also relationshipToParent = "subagent", no launchedBy, never folds.
    const botParent = Object.values(all).find((c) => c.kind === "bot")!;
    const botChild = worker("x-bot-worker-child", botParent.id, "reviewer");
    const botChildShell = shellWith(botChild, all);
    expect(botChildShell.lineage.relationshipToParent).toBe("subagent");
    expect(botChildShell.source.launchedBy).toBeUndefined();
    expect(foldsUnderLauncherRow(botChildShell)).toBe(false);

    // 3. thread.launch child (kind: "user", parent: null, launchedBy set): folds under launcher & tracks live launcher rename.
    const topLevel = (id: string, kind: string): Goat2SidebarCard =>
      ({ ...parent, id, kind, parent: null, pinnedAt: undefined });
    const launchedChild = {
      ...topLevel("x-launched-child", "user"),
      botId: null,
      launchedBy: launch(parent.id, "Stale launch title", null, null),
    };
    const launchedShell = shellWith(launchedChild, all);
    expect(launchedShell.lineage.parentThreadId).toBeNull();
    expect(launchedShell.lineage.relationshipToParent).toBeNull();
    expect(launchedShell.lineage.rootThreadId).toBe(launchedChild.id);
    expect(launchedShell.source.createdBy).toBe("agent");
    expect(launchedShell.source.creationSource).toBe("mcp");
    expect(launchedShell.source.launchedBy).toEqual({
      kind: "launch",
      threadId: parent.id,
      environmentId: null,
      environmentLabel: null,
      threadTitle: parent.title,
      via: "thread_launch",
    });
    expect(foldsUnderLauncherRow(launchedShell)).toBe(true);

    // Renaming the local launcher invalidates shellCache and updates launchedBy.threadTitle.
    const renamedParent = { ...parent, title: parent.title + " (renamed)" };
    const updatedLaunchedShell = shellWith(launchedChild, { ...all, [parent.id]: renamedParent });
    expect(updatedLaunchedShell).not.toBe(launchedShell);
    expect(updatedLaunchedShell.source.launchedBy?.threadTitle).toBe(renamedParent.title);

    // 4. Remote task.create child (kind: "worker", parent: null, launchedBy with environmentId + delegate_task): folds under launcher.
    const remoteChild = {
      ...topLevel("x-remote-task-child", "worker"),
      botId: null,
      launchedBy: { ...launch("remote-parent-1", "Remote orchestrator", "peer-1", "Build Mac"), via: "delegate_task" },
    };
    const remoteShell = shellWith(remoteChild, all);
    expect(remoteShell.lineage.parentThreadId).toBeNull();
    expect(remoteShell.lineage.relationshipToParent).toBeNull();
    expect(remoteShell.lineage.rootThreadId).toBe(remoteChild.id);
    expect(remoteShell.source.createdBy).toBe("agent");
    expect(remoteShell.source.creationSource).toBe("mcp");
    expect(remoteShell.source.launchedBy).toEqual({
      kind: "launch",
      threadId: "remote-parent-1",
      environmentId: "peer-1",
      environmentLabel: "Build Mac",
      threadTitle: "Remote orchestrator",
      via: "delegate_task",
    });
    expect(foldsUnderLauncherRow(remoteShell)).toBe(true);

    // 5. Unknown future via/workKind on launchedBy never breaks v1 schema decode.
    const futureLauncherChild = {
      ...topLevel("x-future-launcher", "user"),
      launchedBy: {
        ...launch(parent.id, parent.title, null, null),
        via: "future_surface_v9",
        workKind: "future_work_kind",
      },
    };
    const futureShell = shellWith(futureLauncherChild, all);
    expect(futureShell).not.toBeNull();
    expect(futureShell.source.launchedBy?.kind).toBe("launch");
    expect(futureShell.source.launchedBy?.via).toBeUndefined();
    expect(futureShell.source.launchedBy?.workKind).toBeUndefined();
    expect(foldsUnderLauncherRow(futureShell)).toBe(true);

    // 6. Normal top-level user thread has createdBy "user", creationSource "web", no launchedBy.
    const topLevelShell = cardShell(parent, all)!;
    expect(topLevelShell.source.createdBy).toBe("user");
    expect(topLevelShell.source.creationSource).toBe("web");
    expect(topLevelShell.lineage.parentThreadId).toBeNull();
    expect(topLevelShell.lineage.relationshipToParent).toBeNull();
    expect(topLevelShell.source.launchedBy).toBeUndefined();

    const unread = { ...parent, id: "x-unread", status: "idle", latestAnswerExcerpt: "Done.", unread: true };
    expect(hasUnseenCompletion(cardShell(unread, all)! as never)).toBe(true);
    const read = { ...unread, id: "x-read", unread: false };
    expect(hasUnseenCompletion(cardShell(read, all)! as never)).toBe(false);
  });
  it("shows a fenced thread (the host stopped writing it) as failed with nothing live and no request (lane C C5-3)", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const stale = { ...base, id: "x-fenced", status: "needs_you", needsYou: { kind: "approval", summary: "run" }, fenced: { at: base.updatedAt, reason: "log_write_failed" } };
    const shell = shellWith(stale, all);
    expect(resolveThreadListStatus(shell)).toBe("failed");
  });
  it("shows a thread whose workspace preparation failed as failed, not live, while its input waits (P5-W S7)", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const waiting = { ...base, id: "x-prep", status: "queued", needsYou: null, workspace: { preparation: "failed" } };
    expect(resolveThreadListStatus(shellWith(waiting, all))).toBe("failed");
    // Preparing (the worktree is still being made) is the queued input it is.
    const preparing = { ...waiting, id: "x-preparing", workspace: { preparation: "preparing" } };
    expect(resolveThreadListStatus(shellWith(preparing, all))).not.toBe("failed");
  });
  it("marks a side chat, so v1's isSideChatThread keeps it out of the thread list (P3-T wp5b)", () => {
    const all = cards();
    const main = Object.values(all)[0]!;
    const side = { ...main, id: "x-side", sideChatOf: main.id, pinnedAt: undefined };
    expect(isSideChatThread(shellWith(side, all))).toBe(true);
    expect(isSideChatThread(cardShell(main, all)!)).toBe(false);
  });
  it("reuses a thread's shell for a new card object with the same content (a cards_reset), and decodes changed content (mesh-30)", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const first = cardShell(base, all)!;
    // The same card again as a new object (a reset sends every card again): the same shell, no decode.
    const again = { ...base };
    expect(cardShell(again, { ...all, [base.id]: again })).toBe(first);
    // A field the shell shows changed: a new shell with it.
    const renamed = { ...base, title: base.title + " (renamed)" };
    const shell = cardShell(renamed, { ...all, [base.id]: renamed })!;
    expect(shell).not.toBe(first);
    expect(shell.title).toBe(base.title + " (renamed)");
  });
  it("follows a lineage root that changes above the parent (a grandparent arrives), with the same card objects (review P2)", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const parent = { ...base, id: "x-parent", parent: { threadId: "x-grand" }, pinnedAt: undefined };
    const child = { ...base, id: "x-child2", parent: { threadId: "x-parent" }, pinnedAt: undefined };
    // The grandparent is not known yet: the parent is the root.
    expect(cardShell(child, { ...all, [parent.id]: parent, [child.id]: child })!.lineage.rootThreadId).toBe("x-parent");
    // It arrives: same child and parent objects, same parent title, a new root.
    const grand = { ...base, id: "x-grand", parent: null, pinnedAt: undefined };
    expect(cardShell(child, { ...all, [grand.id]: grand, [parent.id]: parent, [child.id]: child })!.lineage.rootThreadId).toBe("x-grand");
  });
  it("preserves settledOverride, snoozedUntil, and autoSettleDisabledAt through the card shell projection", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const wakeAt = "2026-12-01T12:00:00.000Z";
    const settledAt = "2026-11-30T01:00:00.000Z";
    const settled = {
      ...base,
      id: "x-settled",
      settledOverride: "settled",
      settledAt,
      snoozedUntil: wakeAt,
      autoSettleDisabledAt: settledAt,
    };
    const shell = shellWith(settled, all);
    expect(shell.settledOverride).toBe("settled");
    expect(shell.settledAt).toBe(settledAt);
    expect(shell.snoozedUntil).toBe(wakeAt);
    expect(shell.autoSettleDisabledAt).toBe(settledAt);

    const active = { ...base, id: "x-active", settledOverride: "active", snoozedUntil: null };
    const activeShell = shellWith(active, all);
    expect(activeShell.settledOverride).toBe("active");
    expect(activeShell.snoozedUntil).toBeNull();
  });
});

describe("cardShell working duration (lane C activeRunStartedAt, goat2 cfd4cba)", () => {
  it("counts a running thread's Working time from its run's start, not from the card's last update", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const started = "2026-11-30T09:00:00.000Z";
    const running = { ...base, id: "x-run", status: "running", needsYou: null, updatedAt: "2026-11-30T09:05:00.000Z", activeRunStartedAt: started };
    expect(resolveThreadWorkingStartedAt(cardShell(running, all)!)).toBe(started);
  });
  it("leaves it unknown (plain Working) while the host has not said when the run started", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const running = { ...base, id: "x-run2", status: "running", needsYou: null, updatedAt: "2026-11-30T09:05:00.000Z" };
    expect(resolveThreadWorkingStartedAt(cardShell(running, all)!)).toBeNull();
  });
});

describe("cardShell machine environment mapping, cache invalidation, and cross-machine launchedBy resolution", () => {
  it("resolves a remote parent and launcher within the correct machine when ids collide", () => {
    const base = Object.values(cards()).find(c => c.kind === "user")!;
    const machine = { nodeId: "peer-a", name: "Peer A" };
    const local = { ...base, id: "same-parent", title: "Local", parent: { threadId: "local-root" } };
    const parent = { ...base, id: "same-parent", title: "Remote", machine, parent: { threadId: "remote-root" } };
    const root = { ...base, id: "remote-root", machine, parent: null };
    const child = { ...base, id: "child", machine, parent: { threadId: parent.id } };
    const launched = { ...base, id: "launched", machine: { nodeId: "peer-b", name: "Peer B" }, parent: null,
      launchedBy: { kind: "launch", threadId: parent.id, environmentId: machine.nodeId, via: "thread_launch" } };
    const all = { [local.id]: local, [threadKey(parent.id, machine)]: parent, [threadKey(root.id, machine)]: root };
    expect(cardShell(child, all)!.lineage.rootThreadId).toBe("remote-root");
    expect(cardShell(launched, all)!.source.launchedBy).toMatchObject({ environmentId: "peer-a", threadTitle: "Remote" });
  });

  it("maps card.machine.nodeId to shell.environmentId and invalidates both byId and shellCache when machine changes", () => {
    const all = cards();
    const base = Object.values(all).find((c) => c.kind === "user")!;
    const localCard: Goat2SidebarCard = { ...base, id: "x-env-flip", machine: undefined };
    expect(cardEnvironmentId(localCard)).toBe(GOAT2_ENVIRONMENT_ID);
    const localShell = shellWith(localCard, all);
    expect(localShell.environmentId).toBe(GOAT2_ENVIRONMENT_ID);

    // Same wire content, new object with machine set -> byId MUST invalidate and produce peer-b environmentId.
    const remoteCardB: Goat2SidebarCard = {
      ...localCard,
      machine: { nodeId: "peer-b", name: "Mac Studio" },
    };
    expect(cardEnvironmentId(remoteCardB)).toBe("peer-b");
    const remoteShellB = shellWith(remoteCardB, all);
    expect(remoteShellB).not.toBe(localShell);
    expect(remoteShellB.environmentId).toBe("peer-b");

    // Machine changes from peer-b to peer-c with identical wire content -> must invalidate again.
    const remoteCardC: Goat2SidebarCard = {
      ...localCard,
      machine: { nodeId: "peer-c", name: "Mac Mini" },
    };
    const remoteShellC = shellWith(remoteCardC, all);
    expect(remoteShellC).not.toBe(remoteShellB);
    expect(remoteShellC.environmentId).toBe("peer-c");
  });

  it("resolves local->remote, remote->same-remote, and remote->other-remote launchedBy and invalidates when launcher arrives or renames", () => {
    const all = cards();
    const base = Object.values(all).find((c) => c.kind === "user")!;

    function user(id: string, title: string, machine: Goat2SidebarCard["machine"]): Goat2SidebarCard {
      return { ...base, id, kind: "user", title, parent: null, machine, pinnedAt: undefined };
    }
    const studio = () => ({ nodeId: "peer-b", name: "Mac Studio" });
    // 1. Local launcher (machine == null) -> remote launched child on peer-b (launchedBy.environmentId = this host's node-a).
    const localLauncher = user("x-local-launcher", "Local Coordinator", undefined);
    const remoteLaunchedByLocal = {
      ...user("x-remote-from-local", "Remote Worker", studio()),
      launchedBy: launch(localLauncher.id, "Stale Local Title", "node-a", "Laptop"),
    };

    // Before local launcher arrives in cards: preserves raw "node-a" and stored threadTitle.
    const beforeLauncher = shellWith(remoteLaunchedByLocal);
    expect(beforeLauncher.environmentId).toBe("peer-b");
    expect(beforeLauncher.source.launchedBy?.environmentId).toBe("node-a");
    expect(beforeLauncher.source.launchedBy?.threadTitle).toBe("Stale Local Title");

    // Once local launcher arrives (same remote card object!): shellCache invalidates and maps environmentId -> GOAT2_ENVIRONMENT_ID.
    const afterLauncher = shellWith(remoteLaunchedByLocal, { [localLauncher.id]: localLauncher });
    expect(afterLauncher).not.toBe(beforeLauncher);
    expect(afterLauncher.environmentId).toBe("peer-b");
    expect(afterLauncher.source.launchedBy?.environmentId).toBe(GOAT2_ENVIRONMENT_ID);
    expect(afterLauncher.source.launchedBy?.threadTitle).toBe("Local Coordinator");

    // Renaming local launcher updates remote child's shell too.
    const renamedLocal = { ...localLauncher, title: "Local Coordinator v2" };
    const afterRename = shellWith(remoteLaunchedByLocal, { [renamedLocal.id]: renamedLocal });
    expect(afterRename).not.toBe(afterLauncher);
    expect(afterRename.source.launchedBy?.threadTitle).toBe("Local Coordinator v2");

    // 2. Remote peer-b -> Remote peer-b (launchedBy.environmentId = null).
    const remoteLauncherB = user("x-remote-launcher-b", "Studio Orchestrator", studio());
    const remoteChildSameHost = {
      ...user("x-remote-child-b", "Studio Child", studio()),
      launchedBy: launch(remoteLauncherB.id, "Stale Studio Title", null, null),
    };
    const sameRemoteShell = shellWith(remoteChildSameHost, { [remoteLauncherB.id]: remoteLauncherB });
    expect(sameRemoteShell.environmentId).toBe("peer-b");
    expect(sameRemoteShell.source.launchedBy?.environmentId).toBeNull();
    expect(sameRemoteShell.source.launchedBy?.threadTitle).toBe("Studio Orchestrator");

    // 3. Remote peer-b -> Remote peer-c (launchedBy.environmentId = "peer-b").
    const remoteChildC = {
      ...user("x-remote-child-c", "Mini Child", { nodeId: "peer-c", name: "Mac Mini" }),
      launchedBy: launch(remoteLauncherB.id, "Stale Studio Title", "peer-b", "Mac Studio"),
    };
    const crossRemoteShell = shellWith(remoteChildC, { [remoteLauncherB.id]: remoteLauncherB });
    expect(crossRemoteShell.environmentId).toBe("peer-c");
    expect(crossRemoteShell.source.launchedBy?.environmentId).toBe("peer-b");
    expect(crossRemoteShell.source.launchedBy?.threadTitle).toBe("Studio Orchestrator");
  });

  it("preserves forkedFrom metadata with explicit runId or fork-seq fallback", () => {
    const all = cards();
    const base = Object.values(all).find((c) => c.kind === "user")!;

    const fork = (id: string, forkedFrom: NonNullable<Goat2SidebarCard["forkedFrom"]>) =>
      shellWith({ ...base, id, parent: null, forkedFrom }, all).forkedFrom;

    expect(fork("x-fork-run", { threadId: base.id, epoch: "e1", seq: 42, runId: "run-99" }))
      .toEqual({ type: "run", threadId: base.id, runId: "run-99" });
    expect(fork("x-fork-seq", { threadId: base.id, seq: 17, runId: null }))
      .toEqual({ type: "run", threadId: base.id, runId: "fork-seq:17" });
    expect(fork("x-fork-blank", { threadId: "   ", seq: 1, runId: null })).toBeNull();
  });

  it("maps worktreePath for worktree workspaces and keeps local checkouts null", () => {
    const all = cards();
    const base = Object.values(all).find((c) => c.kind === "user")!;

    const checkout = (id: string, workspace: NonNullable<Goat2SidebarCard["workspace"]>) =>
      shellWith({ ...base, id, workspace }, all);

    const wtShell = checkout("x-wt-managed", {
      mode: "worktree", managed: true, root: "/repo", preparation: null,
      worktreePath: "/Users/dev/.goat2/worktrees/goat2/goat2_hot_w0a-123",
      branch: "goat2_hot_w0a",
    });
    expect(wtShell.worktreePath).toBe("/Users/dev/.goat2/worktrees/goat2/goat2_hot_w0a-123");
    expect(wtShell.branch).toBe("goat2_hot_w0a");

    const localShell = checkout("x-wt-local", {
      mode: "local", managed: false, root: "/repo", preparation: null,
      worktreePath: "/stale/path", branch: "main",
    });
    expect(localShell.worktreePath).toBeNull();
    expect(localShell.branch).toBe("main");
  });
});

describe("cardShell with this machine's node id", () => {
  it("never folds another machine's launch under this machine's same-id thread", () => {
    const all = cards();
    const local = Object.values(all).find((c) => c.kind === "user" && !c.machine)!;
    const peer = { nodeId: "peer", name: "Peer" };
    // Launched from the thread with the local thread's id on "studio", whose card this map does not hold.
    const foreign: Goat2SidebarCard = { ...local, id: "x-foreign-launch", machine: peer, parent: null, pinnedAt: undefined,
      launchedBy: { kind: "launch", threadId: local.id, environmentId: "studio", environmentLabel: null, threadTitle: "Studio thread" } };
    const map = { ...all, [threadKey(foreign.id, peer)]: foreign };
    const launchedBy = cardShell(foreign, map, "this-mac")!.source.launchedBy!;
    expect(launchedBy.environmentId).toBe("studio");
    expect(launchedBy.threadTitle).toBe("Studio thread");
    // Named by this machine's own node id, it is the local thread.
    const mine: Goat2SidebarCard = { ...foreign, id: "x-mine-launch", launchedBy: { ...foreign.launchedBy!, environmentId: "this-mac" } };
    const mineShell = cardShell(mine, { ...map, [threadKey(mine.id, peer)]: mine }, "this-mac")!;
    expect(mineShell.source.launchedBy!.environmentId).toBe(GOAT2_ENVIRONMENT_ID);
    expect(mineShell.source.launchedBy!.threadTitle).toBe(local.title);
  });

  it("never counts another machine's delegated task as a same-id local thread's background work", () => {
    const all = cards();
    const local: Goat2SidebarCard = { ...Object.values(all).find((c) => c.kind === "user" && !c.machine)!, id: "x-shared-parent", status: "idle", fenced: undefined, children: { running: 0, waiting: 0, total: 0 } as { running: number } };
    const peer = { nodeId: "peer", name: "Peer" };
    const task: Goat2SidebarCard = { ...local, id: "x-foreign-task", machine: peer, status: "running", activeRunId: "run-1",
      launchedBy: { kind: "launch", threadId: local.id, environmentId: "studio", environmentLabel: null, threadTitle: null, via: "delegate_task" } };
    const map = { ...all, [local.id]: local, [threadKey(task.id, peer)]: task };
    expect(cardShell(local, map, "this-mac")!.source.pendingBackgroundTasks ?? []).toEqual([]);
  });
});

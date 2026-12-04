import { describe, expect, it } from "vitest";
import { isSideChatThread } from "@goat/contracts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { foldsUnderLauncherRow } from "@goat/client-runtime/state/launch-fold";
import { hasUnseenCompletion, resolveThreadListStatus } from "@goat/client-runtime/state/thread-list-priority";
import { cardEnvironmentId, cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { resolveThreadWorkingStartedAt } from "@goat/client-runtime/state/models";

const cards = () => Object.fromEntries(Object.values(demoWorld().threads).map((t) => [t.card.id, t.card as unknown as Goat2SidebarCard]));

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
    const workerChild: Goat2SidebarCard = { ...parent, id: "x-worker-child", kind: "worker", botId: null, parent: { threadId: parent.id }, pinnedAt: undefined };
    const workerCards = { ...all, [workerChild.id]: workerChild };
    const workerShell = cardShell(workerChild, workerCards)!;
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
      launchedBy: { kind: "launch", threadId: parent.id, environmentId: null, environmentLabel: null, threadTitle: parent.title, via: "delegate_task" },
    };
    const workerWithLauncherShell = cardShell(workerWithLauncher, { ...all, [workerWithLauncher.id]: workerWithLauncher })!;
    expect(workerWithLauncherShell.lineage.relationshipToParent).toBe("subagent");
    expect(workerWithLauncherShell.source.launchedBy).toBeUndefined();
    expect(foldsUnderLauncherRow(workerWithLauncherShell)).toBe(false);

    // 2. Bot-owned worker subagent: also relationshipToParent = "subagent", no launchedBy, never folds.
    const botParent = Object.values(all).find((c) => c.kind === "bot")!;
    const botChild: Goat2SidebarCard = { ...parent, id: "x-bot-worker-child", kind: "worker", botId: "reviewer", parent: { threadId: botParent.id }, pinnedAt: undefined };
    const botChildShell = cardShell(botChild, { ...all, [botChild.id]: botChild })!;
    expect(botChildShell.lineage.relationshipToParent).toBe("subagent");
    expect(botChildShell.source.launchedBy).toBeUndefined();
    expect(foldsUnderLauncherRow(botChildShell)).toBe(false);

    // 3. thread.launch child (kind: "user", parent: null, launchedBy set): folds under launcher & tracks live launcher rename.
    const launchedChild: Goat2SidebarCard = {
      ...parent,
      id: "x-launched-child",
      kind: "user",
      botId: null,
      parent: null,
      pinnedAt: undefined,
      launchedBy: {
        kind: "launch",
        threadId: parent.id,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Stale launch title",
        via: "thread_launch",
      },
    };
    const launchedCards = { ...all, [launchedChild.id]: launchedChild };
    const launchedShell = cardShell(launchedChild, launchedCards)!;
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
    const updatedLaunchedShell = cardShell(launchedChild, { ...all, [parent.id]: renamedParent, [launchedChild.id]: launchedChild })!;
    expect(updatedLaunchedShell).not.toBe(launchedShell);
    expect(updatedLaunchedShell.source.launchedBy?.threadTitle).toBe(renamedParent.title);

    // 4. Remote task.create child (kind: "worker", parent: null, launchedBy with environmentId + delegate_task): folds under launcher.
    const remoteChild: Goat2SidebarCard = {
      ...parent,
      id: "x-remote-task-child",
      kind: "worker",
      botId: null,
      parent: null,
      pinnedAt: undefined,
      launchedBy: {
        kind: "launch",
        threadId: "remote-parent-1",
        environmentId: "peer-1",
        environmentLabel: "Build Mac",
        threadTitle: "Remote orchestrator",
        via: "delegate_task",
      },
    };
    const remoteShell = cardShell(remoteChild, { ...all, [remoteChild.id]: remoteChild })!;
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
    const futureLauncherChild: Goat2SidebarCard = {
      ...parent,
      id: "x-future-launcher",
      kind: "user",
      parent: null,
      pinnedAt: undefined,
      launchedBy: {
        kind: "launch",
        threadId: parent.id,
        environmentId: null,
        environmentLabel: null,
        threadTitle: parent.title,
        via: "future_surface_v9",
        workKind: "future_work_kind",
      },
    };
    const futureShell = cardShell(futureLauncherChild, { ...all, [futureLauncherChild.id]: futureLauncherChild })!;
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
    const shell = cardShell(stale, { ...all, [stale.id]: stale })!;
    expect(resolveThreadListStatus(shell)).toBe("failed");
  });
  it("shows a thread whose workspace preparation failed as failed, not live, while its input waits (P5-W S7)", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const waiting = { ...base, id: "x-prep", status: "queued", needsYou: null, workspace: { preparation: "failed" } };
    expect(resolveThreadListStatus(cardShell(waiting, { ...all, [waiting.id]: waiting })!)).toBe("failed");
    // Preparing (the worktree is still being made) is the queued input it is.
    const preparing = { ...waiting, id: "x-preparing", workspace: { preparation: "preparing" } };
    expect(resolveThreadListStatus(cardShell(preparing, { ...all, [preparing.id]: preparing })!)).not.toBe("failed");
  });
  it("marks a side chat, so v1's isSideChatThread keeps it out of the thread list (P3-T wp5b)", () => {
    const all = cards();
    const main = Object.values(all)[0]!;
    const side = { ...main, id: "x-side", sideChatOf: main.id, pinnedAt: undefined };
    expect(isSideChatThread(cardShell(side, { ...all, [side.id]: side })!)).toBe(true);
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
    const shell = cardShell(settled, { ...all, [settled.id]: settled })!;
    expect(shell.settledOverride).toBe("settled");
    expect(shell.settledAt).toBe(settledAt);
    expect(shell.snoozedUntil).toBe(wakeAt);
    expect(shell.autoSettleDisabledAt).toBe(settledAt);

    const active = { ...base, id: "x-active", settledOverride: "active", snoozedUntil: null };
    const activeShell = cardShell(active, { ...all, [active.id]: active })!;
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
    const localShell = cardShell(localCard, { ...all, [localCard.id]: localCard })!;
    expect(localShell.environmentId).toBe(GOAT2_ENVIRONMENT_ID);

    // Same wire content, new object with machine set -> byId MUST invalidate and produce peer-b environmentId.
    const remoteCardB: Goat2SidebarCard = {
      ...localCard,
      machine: { nodeId: "peer-b", name: "Mac Studio" },
    };
    expect(cardEnvironmentId(remoteCardB)).toBe("peer-b");
    const remoteShellB = cardShell(remoteCardB, { ...all, [remoteCardB.id]: remoteCardB })!;
    expect(remoteShellB).not.toBe(localShell);
    expect(remoteShellB.environmentId).toBe("peer-b");

    // Machine changes from peer-b to peer-c with identical wire content -> must invalidate again.
    const remoteCardC: Goat2SidebarCard = {
      ...localCard,
      machine: { nodeId: "peer-c", name: "Mac Mini" },
    };
    const remoteShellC = cardShell(remoteCardC, { ...all, [remoteCardC.id]: remoteCardC })!;
    expect(remoteShellC).not.toBe(remoteShellB);
    expect(remoteShellC.environmentId).toBe("peer-c");
  });

  it("resolves local->remote, remote->same-remote, and remote->other-remote launchedBy and invalidates when launcher arrives or renames", () => {
    const all = cards();
    const base = Object.values(all).find((c) => c.kind === "user")!;

    // 1. Local launcher (machine == null) -> remote launched child on peer-b (launchedBy.environmentId = this host's node-a).
    const localLauncher: Goat2SidebarCard = {
      ...base,
      id: "x-local-launcher",
      kind: "user",
      title: "Local Coordinator",
      parent: null,
      machine: undefined,
      pinnedAt: undefined,
    };
    const remoteLaunchedByLocal: Goat2SidebarCard = {
      ...base,
      id: "x-remote-from-local",
      kind: "user",
      title: "Remote Worker",
      parent: null,
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      pinnedAt: undefined,
      launchedBy: {
        kind: "launch",
        threadId: localLauncher.id,
        environmentId: "node-a",
        environmentLabel: "Laptop",
        threadTitle: "Stale Local Title",
        via: "thread_launch",
      },
    };

    // Before local launcher arrives in cards: preserves raw "node-a" and stored threadTitle.
    const beforeLauncher = cardShell(remoteLaunchedByLocal, { [remoteLaunchedByLocal.id]: remoteLaunchedByLocal })!;
    expect(beforeLauncher.environmentId).toBe("peer-b");
    expect(beforeLauncher.source.launchedBy?.environmentId).toBe("node-a");
    expect(beforeLauncher.source.launchedBy?.threadTitle).toBe("Stale Local Title");

    // Once local launcher arrives (same remote card object!): shellCache invalidates and maps environmentId -> GOAT2_ENVIRONMENT_ID.
    const afterLauncher = cardShell(remoteLaunchedByLocal, {
      [localLauncher.id]: localLauncher,
      [remoteLaunchedByLocal.id]: remoteLaunchedByLocal,
    })!;
    expect(afterLauncher).not.toBe(beforeLauncher);
    expect(afterLauncher.environmentId).toBe("peer-b");
    expect(afterLauncher.source.launchedBy?.environmentId).toBe(GOAT2_ENVIRONMENT_ID);
    expect(afterLauncher.source.launchedBy?.threadTitle).toBe("Local Coordinator");

    // Renaming local launcher updates remote child's shell too.
    const renamedLocal = { ...localLauncher, title: "Local Coordinator v2" };
    const afterRename = cardShell(remoteLaunchedByLocal, {
      [renamedLocal.id]: renamedLocal,
      [remoteLaunchedByLocal.id]: remoteLaunchedByLocal,
    })!;
    expect(afterRename).not.toBe(afterLauncher);
    expect(afterRename.source.launchedBy?.threadTitle).toBe("Local Coordinator v2");

    // 2. Remote peer-b -> Remote peer-b (launchedBy.environmentId = null).
    const remoteLauncherB: Goat2SidebarCard = {
      ...base,
      id: "x-remote-launcher-b",
      kind: "user",
      title: "Studio Orchestrator",
      parent: null,
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      pinnedAt: undefined,
    };
    const remoteChildSameHost: Goat2SidebarCard = {
      ...base,
      id: "x-remote-child-b",
      kind: "user",
      title: "Studio Child",
      parent: null,
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      pinnedAt: undefined,
      launchedBy: {
        kind: "launch",
        threadId: remoteLauncherB.id,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Stale Studio Title",
        via: "thread_launch",
      },
    };
    const sameRemoteShell = cardShell(remoteChildSameHost, {
      [remoteLauncherB.id]: remoteLauncherB,
      [remoteChildSameHost.id]: remoteChildSameHost,
    })!;
    expect(sameRemoteShell.environmentId).toBe("peer-b");
    expect(sameRemoteShell.source.launchedBy?.environmentId).toBeNull();
    expect(sameRemoteShell.source.launchedBy?.threadTitle).toBe("Studio Orchestrator");

    // 3. Remote peer-b -> Remote peer-c (launchedBy.environmentId = "peer-b").
    const remoteChildC: Goat2SidebarCard = {
      ...base,
      id: "x-remote-child-c",
      kind: "user",
      title: "Mini Child",
      parent: null,
      machine: { nodeId: "peer-c", name: "Mac Mini" },
      pinnedAt: undefined,
      launchedBy: {
        kind: "launch",
        threadId: remoteLauncherB.id,
        environmentId: "peer-b",
        environmentLabel: "Mac Studio",
        threadTitle: "Stale Studio Title",
        via: "thread_launch",
      },
    };
    const crossRemoteShell = cardShell(remoteChildC, {
      [remoteLauncherB.id]: remoteLauncherB,
      [remoteChildC.id]: remoteChildC,
    })!;
    expect(crossRemoteShell.environmentId).toBe("peer-c");
    expect(crossRemoteShell.source.launchedBy?.environmentId).toBe("peer-b");
    expect(crossRemoteShell.source.launchedBy?.threadTitle).toBe("Studio Orchestrator");
  });

  it("preserves forkedFrom metadata with explicit runId or fork-seq fallback", () => {
    const all = cards();
    const base = Object.values(all).find((c) => c.kind === "user")!;

    const forkedWithRun: Goat2SidebarCard = {
      ...base,
      id: "x-fork-run",
      parent: null,
      forkedFrom: { threadId: base.id, epoch: "e1", seq: 42, runId: "run-99" },
    };
    const withRunShell = cardShell(forkedWithRun, { ...all, [forkedWithRun.id]: forkedWithRun })!;
    expect(withRunShell.forkedFrom).toEqual({
      type: "run",
      threadId: base.id,
      runId: "run-99",
    });

    const forkedWithoutRun: Goat2SidebarCard = {
      ...base,
      id: "x-fork-seq",
      parent: null,
      forkedFrom: { threadId: base.id, seq: 17, runId: null },
    };
    const withoutRunShell = cardShell(forkedWithoutRun, { ...all, [forkedWithoutRun.id]: forkedWithoutRun })!;
    expect(withoutRunShell.forkedFrom).toEqual({
      type: "run",
      threadId: base.id,
      runId: "fork-seq:17",
    });

    const blankFork: Goat2SidebarCard = {
      ...base,
      id: "x-fork-blank",
      parent: null,
      forkedFrom: { threadId: "   ", seq: 1, runId: null },
    };
    expect(cardShell(blankFork, { ...all, [blankFork.id]: blankFork })!.forkedFrom).toBeNull();
  });

  it("maps worktreePath for worktree workspaces and keeps local checkouts null", () => {
    const all = cards();
    const base = Object.values(all).find((c) => c.kind === "user")!;

    const managedWorktree: Goat2SidebarCard = {
      ...base,
      id: "x-wt-managed",
      workspace: {
        mode: "worktree",
        managed: true,
        root: "/repo",
        worktreePath: "/Users/dev/.goat2/worktrees/goat2/goat2_hot_w0a-123",
        branch: "goat2_hot_w0a",
        preparation: null,
      },
    };
    const wtShell = cardShell(managedWorktree, { ...all, [managedWorktree.id]: managedWorktree })!;
    expect(wtShell.worktreePath).toBe("/Users/dev/.goat2/worktrees/goat2/goat2_hot_w0a-123");
    expect(wtShell.branch).toBe("goat2_hot_w0a");

    const localCheckout: Goat2SidebarCard = {
      ...base,
      id: "x-wt-local",
      workspace: {
        mode: "local",
        managed: false,
        root: "/repo",
        worktreePath: "/stale/path",
        branch: "main",
        preparation: null,
      },
    };
    const localShell = cardShell(localCheckout, { ...all, [localCheckout.id]: localCheckout })!;
    expect(localShell.worktreePath).toBeNull();
    expect(localShell.branch).toBe("main");
  });

  it("projects card.pullRequests, watch-hold monitor tasks, fallback empty-branch links, and backgroundWake onto the v1 shell", () => {
    const all = cards();
    const base = Object.values(all).find((c) => c.kind === "user")!;

    const watchedCard: Goat2SidebarCard = {
      ...base,
      id: "x-pr-watched",
      status: "idle",
      needsYou: null,
      activeRunId: null,
      children: { running: 0 },
      backgroundWake: true,
      pullRequests: [
        {
          host: "github.com",
          repository: "goat-si/goat",
          number: 42,
          url: "https://github.com/goat-si/goat/pull/42",
          state: "open",
          title: "Wire card PR state",
          headBranch: "feat/pr-card",
          baseBranch: "goat2",
          isDraft: false,
          updatedAt: "2026-12-04T09:00:00Z",
          linkedAt: "2026-12-04T08:00:00Z",
          reviewDecision: "approved",
          checksState: "pending",
          mergeability: "mergeable",
          watching: true,
          watchHolding: true,
          watchStartedAt: "2026-12-04T08:30:00Z",
        },
        {
          host: "github.com",
          repository: "goat-si/goat",
          number: 43,
          url: "https://github.com/goat-si/goat/pull/43",
          state: "open",
          title: "",
          headBranch: "",
          baseBranch: "",
          isDraft: false,
        },
      ],
    };

    const shell = cardShell(watchedCard, { ...all, [watchedCard.id]: watchedCard });
    expect(shell).not.toBeNull();
    expect(shell!.pullRequests).toHaveLength(2);
    expect(shell!.pullRequests[0]).toMatchObject({
      host: "github.com",
      repository: "goat-si/goat",
      number: 42,
      url: "https://github.com/goat-si/goat/pull/42",
      snapshot: {
        state: "open",
        title: "Wire card PR state",
        headBranch: "feat/pr-card",
        baseBranch: "goat2",
        reviewDecision: "approved",
        checksState: "pending",
        mergeability: "mergeable",
      },
      watch: {
        checksPending: true,
      },
    });
    // Fallback link with empty title/branches must emit snapshot: null so v1 schema decode never fails.
    expect(shell!.pullRequests[1]?.snapshot).toBeNull();
    // Active holding watch emits awaited monitor task and holds thread in Waiting status.
    expect(shell!.pendingBackgroundTasks).toEqual([
      expect.objectContaining({
        taskId: "pull-request-watch:github.com/goat-si/goat#42",
        kind: "monitor",
        description: "Watching pull request #42",
        awaited: true,
      }),
    ]);
    expect(resolveThreadListStatus(shell!)).toBe("waiting");
    expect(shell!.source.latestRunBackgroundWake).toBe(true);

    // Watch with checks finished (watchHolding = false) does NOT hold Working/Waiting.
    const notHoldingCard: Goat2SidebarCard = {
      ...watchedCard,
      id: "x-pr-watched-done-checks",
      backgroundWake: false,
      pullRequests: [
        {
          ...watchedCard.pullRequests![0]!,
          checksState: "passing",
          watchHolding: false,
        },
      ],
    };
    const notHoldingShell = cardShell(notHoldingCard, { ...all, [notHoldingCard.id]: notHoldingCard })!;
    expect(notHoldingShell.pullRequests[0]?.watch?.checksPending).toBe(false);
    expect(notHoldingShell.pendingBackgroundTasks).toEqual([
      expect.objectContaining({
        taskId: "pull-request-watch:github.com/goat-si/goat#42",
        kind: "monitor",
      }),
    ]);
    expect(notHoldingShell.pendingBackgroundTasks?.[0]?.awaited).toBeUndefined();
    expect(resolveThreadListStatus(notHoldingShell)).not.toBe("waiting");
    expect(notHoldingShell.source.latestRunBackgroundWake).toBeUndefined();

    // Merged PR watch holds nothing in pendingBackgroundTasks (matches v1 orchestrationV2PendingBackgroundWork.ts:336).
    const mergedCard: Goat2SidebarCard = {
      ...watchedCard,
      id: "x-pr-merged",
      pullRequests: [
        {
          ...watchedCard.pullRequests![0]!,
          state: "merged",
          mergedAt: "2026-12-04T09:10:00Z",
          closedAt: "2026-12-04T09:10:00Z",
        },
      ],
    };
    const mergedShell = cardShell(mergedCard, { ...all, [mergedCard.id]: mergedCard })!;
    expect(mergedShell.pendingBackgroundTasks).toEqual([]);
    expect(mergedShell.pullRequests[0]?.snapshot?.mergedAt).toBe("2026-12-04T09:10:00Z");
    expect(mergedShell.pullRequests[0]?.snapshot?.closedAt).toBe("2026-12-04T09:10:00Z");
  });
});

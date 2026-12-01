import { describe, expect, it } from "vitest";
import { isSideChatThread } from "@goat/contracts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { foldsUnderLauncherRow } from "@goat/client-runtime/state/launch-fold";
import { hasUnseenCompletion, resolveThreadListStatus } from "@goat/client-runtime/state/thread-list-priority";
import { cardShell, isSidebarLaunchedWorker, type Goat2SidebarCard } from "./cardShell.ts";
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
  it("projects a non-bot worker child as a v1 launched thread, keeps bot-owned and non-worker children as subagents, and shows an unread finished thread as unseen", () => {
    const all = cards();
    const parent = Object.values(all).find((c) => c.kind === "user")!;
    const workerChild = { ...parent, id: "x-worker-child", kind: "worker", botId: null, parent: { threadId: parent.id }, pinnedAt: undefined };
    const workerCards = { ...all, [workerChild.id]: workerChild };
    expect(isSidebarLaunchedWorker(workerChild, workerCards)).toBe(true);
    const workerShell = cardShell(workerChild, workerCards)!;
    expect(workerShell.lineage.parentThreadId).toBe(parent.id);
    expect(workerShell.lineage.relationshipToParent).toBeNull();
    expect(workerShell.source.launchedBy).toEqual({
      kind: "launch",
      threadId: parent.id,
      environmentId: null,
      environmentLabel: null,
      threadTitle: parent.title,
      via: "thread_launch",
    });
    expect(workerShell.source.createdBy).toBe("agent");
    expect(workerShell.source.creationSource).toBe("mcp");
    expect(foldsUnderLauncherRow(workerShell)).toBe(true);
    // Renaming the parent invalidates the child's cache entry and updates launchedBy.threadTitle.
    const renamedParent = { ...parent, title: parent.title + " (renamed)" };
    const updatedWorkerShell = cardShell(workerChild, { ...all, [parent.id]: renamedParent, [workerChild.id]: workerChild })!;
    expect(updatedWorkerShell).not.toBe(workerShell);
    expect(updatedWorkerShell.source.launchedBy?.threadTitle).toBe(renamedParent.title);

    // Bot-owned worker children (`botId != null` or parent `kind === "bot"`) stay on the subagent path
    // so they never appear as orphan top-level rows in the Threads sidebar (where bot cards are omitted).
    const botParent = Object.values(all).find((c) => c.kind === "bot")!;
    const botChild = { ...parent, id: "x-bot-worker-child", kind: "worker", botId: "reviewer", parent: { threadId: botParent.id }, pinnedAt: undefined };
    const botChildCards = { ...all, [botChild.id]: botChild };
    expect(isSidebarLaunchedWorker(botChild, botChildCards)).toBe(false);
    const botChildShell = cardShell(botChild, botChildCards)!;
    expect(botChildShell.lineage.relationshipToParent).toBe("subagent");
    expect(botChildShell.source.launchedBy).toBeUndefined();
    expect(foldsUnderLauncherRow(botChildShell)).toBe(false);

    // Even if `botId` is null, arriving bot parent invalidates the cache and demotes to subagent.
    const lateBotChild = { ...parent, id: "x-late-bot-child", kind: "worker", botId: null, parent: { threadId: "x-bot-parent" }, pinnedAt: undefined };
    const beforeBotParent = cardShell(lateBotChild, { [lateBotChild.id]: lateBotChild })!;
    expect(foldsUnderLauncherRow(beforeBotParent)).toBe(true);
    const lateBotParent = { ...botParent, id: "x-bot-parent", kind: "bot" };
    const afterBotParent = cardShell(lateBotChild, { [lateBotChild.id]: lateBotChild, [lateBotParent.id]: lateBotParent })!;
    expect(afterBotParent.lineage.relationshipToParent).toBe("subagent");
    expect(foldsUnderLauncherRow(afterBotParent)).toBe(false);

    const subagentChild = { ...parent, id: "x-child", kind: "user", botId: null, parent: { threadId: parent.id }, pinnedAt: undefined };
    const subagentShell = cardShell(subagentChild, { ...all, [subagentChild.id]: subagentChild })!;
    expect(subagentShell.lineage.parentThreadId).toBe(parent.id);
    expect(subagentShell.lineage.relationshipToParent).toBe("subagent");
    expect(subagentShell.source.launchedBy).toBeUndefined();
    expect(foldsUnderLauncherRow(subagentShell)).toBe(false);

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

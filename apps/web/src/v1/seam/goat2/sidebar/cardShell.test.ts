import { describe, expect, it } from "vitest";
import { isSideChatThread } from "@goat/contracts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { foldsUnderLauncherRow } from "@goat/client-runtime/state/launch-fold";
import { hasUnseenCompletion, resolveThreadListStatus, resolveThreadPriorityRank } from "@goat/client-runtime/state/thread-list-priority";
import { canSnooze, effectiveSnoozed, threadWokeAt } from "@goat/client-runtime/state/thread-settled";
import { cardShell, snoozeWakeOf, type Goat2SidebarCard } from "./cardShell.ts";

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
  it("folds a launched child under its launcher, and shows an unread finished thread as unseen", () => {
    const all = cards();
    const parent = Object.values(all)[0]!;
    const child = { ...parent, id: "x-child", parent: { threadId: parent.id }, pinnedAt: undefined };
    const shell = cardShell(child, { ...all, [child.id]: child })!;
    expect(shell.lineage.parentThreadId).toBe(parent.id);
    expect(foldsUnderLauncherRow(shell)).toBe(true);
    const unread = { ...parent, id: "x-unread", status: "idle", latestAnswerExcerpt: "Done.", unread: true };
    expect(hasUnseenCompletion(cardShell(unread, all)! as never)).toBe(true);
    const read = { ...unread, id: "x-read", unread: false };
    expect(hasUnseenCompletion(cardShell(read, all)! as never)).toBe(false);
  });
  it("marks a side chat, so v1's isSideChatThread keeps it out of the thread list (P3-T wp5b)", () => {
    const all = cards();
    const main = Object.values(all)[0]!;
    const side = { ...main, id: "x-side", sideChatOf: main.id, pinnedAt: undefined };
    expect(isSideChatThread(cardShell(side, { ...all, [side.id]: side })!)).toBe(true);
    expect(isSideChatThread(cardShell(main, all)!)).toBe(false);
  });
+  // P5-U review r1: snooze wakes read the card's own times (C5-2c), as the host does (thread_actions/rules.rs).
  describe("snooze times", () => {
    const all = cards();
    const base = { ...Object.values(all)[0]!, pinnedAt: undefined, parent: null, status: "idle", needsYou: null, latestAnswerExcerpt: "Done.", unread: false };
    const NOW = "2026-11-28T06:41:00.000Z";
    const shellOf = (card: Goat2SidebarCard) => cardShell(card, { ...all, [card.id]: card })!;
    const snoozed = { snoozedAt: "2026-11-28T06:00:00.000Z", snoozedUntil: "2026-11-28T09:00:00.000Z" };
    it("a question asked before the snooze stays snoozed after an unrelated card update", () => {
      const card = { ...base, id: "s-q-old", status: "needs_you", needsYou: { kind: "question", summary: "?" }, needsYouAt: "2026-11-28T05:00:00.000Z", openAsks: 1, updatedAt: "2026-11-28T06:30:00.000Z", ...snoozed };
      expect(effectiveSnoozed(shellOf(card), { now: NOW })).toBe(true);
    });
    it("a question with an unknown time, or one of several, keeps the thread visible", () => {
      const ask = { status: "needs_you", needsYou: { kind: "question", summary: "?" }, updatedAt: "2026-11-28T05:30:00.000Z", ...snoozed };
      expect(effectiveSnoozed(shellOf({ ...base, id: "s-q-unknown", ...ask }), { now: NOW })).toBe(false);
      expect(effectiveSnoozed(shellOf({ ...base, id: "s-q-many", ...ask, needsYouAt: "2026-11-28T05:00:00.000Z", openAsks: 2 }), { now: NOW })).toBe(false);
    });
    it("a failure wakes only when its run finished after the snooze; an unknown finish never does", () => {
      const failed = { status: "failed", updatedAt: "2026-11-28T06:30:00.000Z", ...snoozed };
      expect(effectiveSnoozed(shellOf({ ...base, id: "s-f-old", ...failed, latestRunCompletedAt: "2026-11-28T05:00:00.000Z" }), { now: NOW })).toBe(true);
      expect(effectiveSnoozed(shellOf({ ...base, id: "s-f-unknown", ...failed }), { now: NOW })).toBe(true);
      expect(effectiveSnoozed(shellOf({ ...base, id: "s-f-new", ...failed, latestRunCompletedAt: "2026-11-28T06:20:00.000Z" }), { now: NOW })).toBe(false);
    });
    it("an unrelated card update does not read as a queued message (Snooze stays offered)", () => {
      const card = { ...base, id: "s-idle", latestAnswerExcerpt: "", updatedAt: NOW, lastActivityAt: "2026-11-28T03:00:00.000Z" };
      expect(canSnooze(shellOf(card), { now: NOW })).toBe(true);
    });
    it("a snooze that ran out ranks the thread in Priority until the person sees the wake", () => {
      const ran = { ...base, id: "s-woke", latestRunCompletedAt: "2026-11-28T05:00:00.000Z", updatedAt: "2026-11-28T06:00:00.000Z", snoozedAt: "2026-11-28T06:00:00.000Z", snoozedUntil: "2026-11-28T06:30:00.000Z" };
      const shell = shellOf(ran);
      expect(effectiveSnoozed(shell, { now: NOW })).toBe(false);
      expect(resolveThreadPriorityRank({ thread: shell, wokeAt: threadWokeAt(shell, { now: NOW }), hasChildAttention: false })).toBe(2);
      const seen = shellOf({ ...ran, id: "s-woke-seen", wokeAckAt: "2026-11-28T06:30:00.000Z" });
      expect(resolveThreadPriorityRank({ thread: seen, wokeAt: threadWokeAt(seen, { now: NOW }), hasChildAttention: false })).toBeNull();
    });
    it("a snooze the host retired wakes at lastSnoozeWakeAt, and the same seen wake keeps it out of Priority", () => {
      const retired = { ...base, id: "s-retired", latestRunCompletedAt: "2026-11-28T05:00:00.000Z", updatedAt: "2026-11-28T06:31:00.000Z", lastSnoozeWakeAt: "2026-11-28T06:30:00.000Z" };
      const shell = shellOf(retired);
      expect(snoozeWakeOf(shell, retired, NOW)).toBe("2026-11-28T06:30:00.000Z");
      expect(resolveThreadPriorityRank({ thread: shell, wokeAt: snoozeWakeOf(shell, retired, NOW), hasChildAttention: false })).toBe(2);
      const seenCard = { ...retired, id: "s-retired-seen", wokeAckAt: "2026-11-28T06:30:00.000Z" };
      const seen = shellOf(seenCard);
      expect(resolveThreadPriorityRank({ thread: seen, wokeAt: snoozeWakeOf(seen, seenCard, NOW), hasChildAttention: false })).toBeNull();
      // Still snoozed: lastSnoozeWakeAt is an earlier wake, not this one.
      const again = { ...retired, id: "s-again", snoozedAt: "2026-11-28T06:35:00.000Z", snoozedUntil: "2026-11-28T09:00:00.000Z" };
      expect(snoozeWakeOf(shellOf(again), again, NOW)).toBeNull();
    });
  });
});

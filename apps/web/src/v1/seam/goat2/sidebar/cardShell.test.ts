import { describe, expect, it } from "vitest";
import { isSideChatThread } from "@goat/contracts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { foldsUnderLauncherRow } from "@goat/client-runtime/state/launch-fold";
import { hasUnseenCompletion, resolveThreadListStatus } from "@goat/client-runtime/state/thread-list-priority";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";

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
  it("shows a fenced thread (the host stopped writing it) as failed with nothing live and no request (lane C C5-3)", () => {
    const all = cards();
    const base = Object.values(all)[0]!;
    const stale = { ...base, id: "x-fenced", status: "needs_you", needsYou: { kind: "approval", summary: "run" }, fenced: { at: base.updatedAt, reason: "log_write_failed" } };
    const shell = cardShell(stale, { ...all, [stale.id]: stale })!;
    expect(resolveThreadListStatus(shell)).toBe("failed");
  });
  it("marks a side chat, so v1's isSideChatThread keeps it out of the thread list (P3-T wp5b)", () => {
    const all = cards();
    const main = Object.values(all)[0]!;
    const side = { ...main, id: "x-side", sideChatOf: main.id, pinnedAt: undefined };
    expect(isSideChatThread(cardShell(side, { ...all, [side.id]: side })!)).toBe(true);
    expect(isSideChatThread(cardShell(main, all)!)).toBe(false);
  });
});

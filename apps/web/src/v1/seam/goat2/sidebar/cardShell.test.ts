import { describe, expect, it } from "vitest";
import { isSideChatThread } from "@goat/contracts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { foldsUnderLauncherRow } from "@goat/client-runtime/state/launch-fold";
import { hasUnseenCompletion, resolveThreadListStatus } from "@goat/client-runtime/state/thread-list-priority";
import { rowPreviewOf, cardShell, type Goat2SidebarCard } from "./cardShell.ts";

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
    // A launcher's new title reaches its child's shell (the wire shell carries it).
    const child = { ...base, id: "x-launched", parent: { threadId: base.id }, pinnedAt: undefined };
    const before = cardShell(child, { ...all, [child.id]: child })!;
    const after = cardShell({ ...child }, { ...all, [base.id]: renamed, [child.id]: child })!;
    expect(after).not.toBe(before);
    expect(after.source.launchedBy?.threadTitle).toBe(base.title + " (renamed)");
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

describe("rowPreviewOf (owner 2026-11-30 three-line rows)", () => {
  it("is what the thread waits on, else the first non-empty line of the latest answer, else null", () => {
    expect(rowPreviewOf({ needsYou: { kind: "approval", summary: "Run pnpm install?" }, latestAnswerExcerpt: "Done." })).toBe("Run pnpm install?");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "  " + String.fromCharCode(10) + "First line" + String.fromCharCode(10) + "second" })).toBe("First line");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "" })).toBeNull();
    // Markdown never shows: heading, list, quote and numbered markers, bold, inline code and link targets are dropped, a
    // code fence line is skipped, and snake_case names keep their underscores (cc-03 P3 on 91f31085).
    const nlc = String.fromCharCode(10);
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "# Summary" })).toBe("Summary");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "- **Done:** ran `pnpm test`" })).toBe("Done: ran pnpm test");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "> quoted [the docs](https://x.y/z)" })).toBe("quoted the docs");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "1. first step" })).toBe("first step");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "> - nested item" })).toBe("nested item");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "- [ ] write the test" })).toBe("write the test");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "2*3 for *.ts in __init__, *really* fine" })).toBe("2*3 for *.ts in __init__, really fine");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "![diagram](https://x.y/d.png) attached" })).toBe("diagram attached");
    expect(rowPreviewOf({ needsYou: null, latestAnswerExcerpt: "```ts" + nlc + "const run_tests = 1;" })).toBe("const run_tests = 1;");
  });
});

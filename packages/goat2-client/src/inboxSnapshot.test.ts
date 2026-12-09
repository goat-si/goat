import type { DecisionItem, HostFrame } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { MAX_INBOX_ITEMS, MAX_INBOX_PARTS, foldInboxSnapshot, type InboxPartial } from "./inboxSnapshot.ts";

type InboxFrame = Extract<HostFrame, { type: "inbox" }>;
const item = (n: number) => ({ id: `i-${n}` }) as unknown as DecisionItem;
const items = (from: number, count: number) => Array.from({ length: count }, (_, i) => item(from + i));
const frame = (over: Record<string, unknown> = {}): InboxFrame =>
  ({ type: "inbox", subId: "s", items: [], ...over }) as InboxFrame;
const part = (snapshotId: string, index: number, last: boolean) => ({ snapshotId, index, last });

/** Folds frames in order and stops at the first resync, as the web host client does. */
function run(frames: InboxFrame[]) {
  let partial: InboxPartial | null = null;
  const steps = [];
  for (const f of frames) {
    const step = foldInboxSnapshot(partial, f);
    steps.push(step);
    if (step.kind === "partial") partial = step.partial;
    else if (step.kind === "resync") break;
    else partial = null;
  }
  return { steps, last: steps[steps.length - 1]!, partial };
}

describe("foldInboxSnapshot", () => {
  it("publishes a whole list at once and passes unreadable only when present", () => {
    const whole = foldInboxSnapshot(null, frame({ items: items(0, 2) }));
    expect(whole).toEqual({ kind: "complete", items: items(0, 2) });
    expect("unreadable" in whole).toBe(false);
    const unreadable = [{ threadId: "t" }] as unknown as InboxFrame["unreadable"];
    expect(foldInboxSnapshot(null, frame({ items: [], unreadable }))).toEqual({ kind: "complete", items: [], unreadable });
  });

  it("refuses malformed items and part metadata without throwing", () => {
    const reasons = [
      frame({ items: "nope" as unknown as DecisionItem[] }),
      frame({ part: null as unknown as InboxFrame["part"] }),
      frame({ part: [] as unknown as InboxFrame["part"] }),
      frame({ part: part("", 0, true) }),
      frame({ part: { snapshotId: "a", index: 0, last: "false" } as unknown as InboxFrame["part"] }),
      frame({ part: part("a", -1, true) }),
      frame({ part: part("a", 0.5, true) }),
      frame({ part: part("a", Number.MAX_SAFE_INTEGER + 1, true) }),
      frame({ part: part("a", 0, false), unreadable: [] }),
    ].map((f) => foldInboxSnapshot(null, f));
    expect(reasons.map((s) => (s.kind === "resync" ? s.reason : s.kind))).toEqual([
      "Received malformed inbox frame: items must be an array.",
      ...Array(8).fill("Received invalid split inbox part metadata."),
    ]);
  });

  it("assembles parts in order, in one array, and completes on the last part", () => {
    const { steps, last } = run([
      frame({ items: items(0, 2), part: part("a", 0, false) }),
      frame({ items: items(2, 1), part: part("a", 1, false) }),
      frame({ items: items(3, 2), part: part("a", 2, true), unreadable: [] }),
    ]);
    expect(steps.map((s) => s.kind)).toEqual(["partial", "partial", "complete"]);
    expect(steps[0]).toMatchObject({ kind: "partial", partial: { snapshotId: "a", nextIndex: 1 } });
    expect(last).toEqual({ kind: "complete", items: items(0, 5), unreadable: [] });
    // A single last part 0 needs no partial.
    expect(foldInboxSnapshot(null, frame({ items: items(0, 1), part: part("b", 0, true) }))).toEqual({ kind: "complete", items: items(0, 1) });
  });

  it("asks for a resync on a whole list mid-snapshot, a wrong first index, a gap or another snapshot", () => {
    const open = foldInboxSnapshot(null, frame({ items: items(0, 1), part: part("a", 0, false) }));
    if (open.kind !== "partial") throw new Error("expected partial");
    expect(foldInboxSnapshot(open.partial, frame({ items: [] }))).toEqual({ kind: "resync", reason: "Received whole inbox frame during an incomplete split snapshot." });
    expect(foldInboxSnapshot(null, frame({ part: part("a", 1, true) }))).toEqual({ kind: "resync", reason: "Expected first inbox part index 0, received 1." });
    expect(foldInboxSnapshot(open.partial, frame({ part: part("a", 2, true) }))).toEqual({ kind: "resync", reason: "Out-of-order inbox part a#2." });
    expect(foldInboxSnapshot(open.partial, frame({ part: part("b", 1, true) }))).toEqual({ kind: "resync", reason: "Out-of-order inbox part b#1." });
    expect(foldInboxSnapshot(open.partial, frame({ part: part("b", 0, false) }))).toEqual({ kind: "resync", reason: "Out-of-order inbox part b#0." });
    // A refused part leaves the open snapshot as it was.
    expect(open.partial.items).toEqual(items(0, 1));
    expect(open.partial.nextIndex).toBe(1);
  });

  it("enforces the part cap and the item cap at the edges", () => {
    const parts = Array.from({ length: MAX_INBOX_PARTS }, (_, i) => frame({ items: [item(i)], part: part("p", i, i === MAX_INBOX_PARTS - 1) }));
    expect(run(parts).last).toMatchObject({ kind: "complete" });
    const tooMany = parts.map((f, i) => (i === MAX_INBOX_PARTS - 1 ? frame({ part: part("p", i, false) }) : f));
    tooMany.push(frame({ part: part("p", MAX_INBOX_PARTS, true) }));
    expect(run(tooMany).last).toEqual({ kind: "resync", reason: `Split inbox snapshot exceeded part cap (${MAX_INBOX_PARTS}).` });

    expect(foldInboxSnapshot(null, frame({ items: items(0, MAX_INBOX_ITEMS + 1) }))).toEqual({ kind: "resync", reason: `Inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).` });
    expect(foldInboxSnapshot(null, frame({ items: items(0, MAX_INBOX_ITEMS + 1), part: part("x", 0, false) }))).toEqual({ kind: "resync", reason: `Split inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).` });
    const exact = run([frame({ items: items(0, 30_000), part: part("c", 0, false) }), frame({ items: items(30_000, 20_000), part: part("c", 1, true) })]);
    expect(exact.last.kind === "complete" && exact.last.items.length).toBe(MAX_INBOX_ITEMS);
    const over = run([frame({ items: items(0, 30_000), part: part("d", 0, false) }), frame({ items: items(30_000, 20_001), part: part("d", 1, true) })]);
    expect(over.last).toEqual({ kind: "resync", reason: `Split inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).` });
  });
});

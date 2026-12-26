import { describe, expect, it } from "vitest";
import { ReadVisits, excerptKey, isThreadUnread, prunedReadState } from "./readState.ts";

const card = (patch: { id?: string; appliedSeq?: number; latestAnswerExcerpt?: string; unread?: boolean | undefined } = {}) => ({ id: "t", appliedSeq: 10, latestAnswerExcerpt: "Done.", ...patch });
const pos = { t: { seq: 10, excerpt: "Done." } };

const marks = (patch: Partial<{ positions: Record<string, { seq: number; excerpt: string }>; firstSeen: Record<string, string>; hostReadState: boolean }> = {}) => ({ positions: {}, firstSeen: {}, hostReadState: false, ...patch });
describe("thread read state without host read state", () => {
  it("ignores stale silent bot answers without hiding a user thread literal", () => {
    const update = card({ appliedSeq: 12, latestAnswerExcerpt: "`NO_REPLY`" });
    expect(isThreadUnread({ ...update, kind: "bot" }, null, marks({ positions: pos }))).toBe(false);
    expect(isThreadUnread({ ...update, kind: "user" }, null, marks({ positions: pos }))).toBe(true);
  });

  it("unread only when a new answer arrived after the last read here", () => {
    expect(isThreadUnread(card(), null, marks({ positions: pos }))).toBe(false);
    expect(isThreadUnread(card({ appliedSeq: 11 }), null, marks({ positions: pos }))).toBe(false); // a rename or pin
    expect(isThreadUnread(card({ appliedSeq: 12, latestAnswerExcerpt: "New answer." }), null, marks({ positions: pos }))).toBe(true);
  });
  it("a never-opened thread is unread once a new answer arrives after it was first seen here", () => {
    expect(isThreadUnread(card(), null, marks({ firstSeen: { t: "Done." } }))).toBe(false);
    expect(isThreadUnread(card({ latestAnswerExcerpt: "New answer." }), null, marks({ firstSeen: { t: "Done." } }))).toBe(true);
    expect(isThreadUnread(card(), null, marks())).toBe(false); // not seen yet
    // First seen after the first sync, already answered: its answer is news.
    expect(isThreadUnread(card(), null, marks({ firstSeen: { t: "" } }))).toBe(true);
  });
});

describe("thread read state with host read state", () => {
  it("the host flag decides; omitted means read (also when another client read it)", () => {
    expect(isThreadUnread(card({ unread: true }), null, marks({ hostReadState: true }))).toBe(true);
    expect(isThreadUnread(card({ latestAnswerExcerpt: "Newer." }), null, marks({ hostReadState: true, positions: pos }))).toBe(false);
  });
  it("a read here not yet reflected by the host overrides its flag until anything else happens", () => {
    expect(isThreadUnread(card({ unread: true }), null, marks({ hostReadState: true, positions: pos }))).toBe(false);
    expect(isThreadUnread(card({ unread: true, appliedSeq: 14 }), null, marks({ hostReadState: true, positions: pos }))).toBe(true);
  });
  it("the open thread is never unread", () => {
    expect(isThreadUnread(card({ unread: true }), "t", marks({ hostReadState: true }))).toBe(false);
  });
});

describe("overlapping reads", () => {
  it("out-of-order refusals show the last confirmed position", () => {
    const v = new ReadVisits<number>();
    const a = v.begin("t", 1);
    const b = v.begin("t", 5);
    expect(v.settle("t", b, false, 7)).toEqual({ restore: true, position: 1 });
    expect(v.settle("t", a, false, 5)).toEqual({ restore: true, position: 1 });
  });
  it("an older refusal after a newer success keeps the newer position", () => {
    const v = new ReadVisits<number>();
    const a = v.begin("t", undefined);
    const b = v.begin("t", 5);
    expect(v.settle("t", b, true, 7)).toEqual({ restore: true, position: 7 });
    expect(v.settle("t", a, false, 5)).toEqual({ restore: true, position: 7 });
  });
  it("an older success after a newer refusal becomes the shown position", () => {
    const v = new ReadVisits<number>();
    const a = v.begin("t", 1);
    const b = v.begin("t", 5);
    expect(v.settle("t", b, false, 7)).toEqual({ restore: true, position: 1 });
    expect(v.settle("t", a, true, 5)).toEqual({ restore: true, position: 5 });
  });
  it("two successful visits settling in reverse order keep the newer position", () => {
    const v = new ReadVisits<number>();
    const a = v.begin("t", 1);
    const b = v.begin("t", 5);
    expect(v.settle("t", b, true, 7)).toEqual({ restore: true, position: 7 });
    expect(v.settle("t", a, true, 5)).toEqual({ restore: true, position: 7 });
  });
  it("while the newest visit is pending, older settlements change nothing", () => {
    const v = new ReadVisits<number>();
    const a = v.begin("t", 1);
    v.begin("t", 5);
    expect(v.settle("t", a, true, 5)).toEqual({ restore: false, position: undefined });
  });
  it("three visits: newest refused, middle confirmed while the oldest is pending, oldest refused", () => {
    const v = new ReadVisits<number>();
    const a = v.begin("t", 1); // seq 5
    const b = v.begin("t", 5); // seq 7
    const c = v.begin("t", 7); // seq 9
    expect(v.settle("t", c, false, 9)).toEqual({ restore: true, position: 1 });
    expect(v.settle("t", b, true, 7)).toEqual({ restore: true, position: 7 });
    expect(v.settle("t", a, false, 5)).toEqual({ restore: true, position: 7 });
  });
});

describe("remembered answers are short keys", () => {
  it("excerptKey is small and stable, and both keys and older raw excerpts compare", () => {
    const long = "x".repeat(280);
    expect(excerptKey(long).length).toBeLessThan(16);
    expect(excerptKey(long)).toBe(excerptKey("x".repeat(280)));
    expect(excerptKey("Done.")).not.toBe(excerptKey("Done!"));
    expect(excerptKey("")).toBe("");
    expect(isThreadUnread(card(), null, marks({ positions: { t: { seq: 10, excerpt: excerptKey("Done.") } } }))).toBe(false);
    expect(isThreadUnread(card({ latestAnswerExcerpt: "New." }), null, marks({ firstSeen: { t: excerptKey("Done.") } }))).toBe(true);
    expect(isThreadUnread(card(), null, marks({ firstSeen: { t: "Done." } }))).toBe(false); // stored by an older build
  });
});

describe("stored read state is pruned after a full card sync", () => {
  it("drops threads the host no longer sends and the old readMarks map", () => {
    const st = { readPositions: { a: { seq: 1, excerpt: "" }, gone: { seq: 2, excerpt: "" } }, firstSeenAnswers: { b: "", gone2: "" }, readMarks: { a: "2026" } };
    const known = (id: string) => id === "a" || id === "b";
    expect(prunedReadState(st, known)).toEqual({ readPositions: { a: { seq: 1, excerpt: "" } }, firstSeenAnswers: { b: "" }, readMarks: {} });
    expect(prunedReadState({ readPositions: { a: { seq: 1, excerpt: "" } }, firstSeenAnswers: { b: "" }, readMarks: {} }, known)).toBeNull();
  });

  it("clears host-confirmed readPositions when hostReadState is true, keeps live unconfirmed reads, and caps excess off-page entries to 100", () => {
    const readPositions: Record<string, { seq: number; excerpt: string }> = {
      confirmedRead: { seq: 10, excerpt: "" },
      supersededUnread: { seq: 5, excerpt: "" },
      pendingUnread: { seq: 10, excerpt: "" },
    };
    for (let i = 0; i < 150; i++) {
      readPositions[`offpage-${i}`] = { seq: 1, excerpt: "" };
    }
    const cards: Record<string, { appliedSeq: number; unread?: boolean | undefined }> = {
      confirmedRead: { appliedSeq: 10 },
      supersededUnread: { appliedSeq: 12, unread: true },
      pendingUnread: { appliedSeq: 10, unread: true },
    };
    const pruned = prunedReadState(
      { readPositions, firstSeenAnswers: {}, readMarks: {} },
      () => true,
      {
        hostReadState: true,
        isConfirmedByHost: (id, pos) => {
          const c = cards[id];
          return c !== undefined && (c.unread !== true || c.appliedSeq > pos.seq);
        },
        isPendingLiveRead: (id, pos) => {
          const c = cards[id];
          return c !== undefined && c.unread === true && c.appliedSeq <= pos.seq;
        },
      },
    );
    expect(pruned).not.toBeNull();
    const kept = pruned!.readPositions!;
    expect(kept.confirmedRead).toBeUndefined();
    expect(kept.supersededUnread).toBeUndefined();
    expect(kept.pendingUnread).toEqual({ seq: 10, excerpt: "" });
    // Off-page entries are capped to the 100 newest (keeping pendingUnread exempt).
    const offpageKeys = Object.keys(kept).filter((k) => k.startsWith("offpage-"));
    expect(offpageKeys).toHaveLength(100);
    expect(kept["offpage-0"]).toBeUndefined();
    expect(kept["offpage-149"]).toEqual({ seq: 1, excerpt: "" });
  });
});

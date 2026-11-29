import { describe, expect, it } from "vitest";
import { ReadVisits, isThreadUnread } from "./readState.ts";

const card = (patch: { id?: string; appliedSeq?: number; latestAnswerExcerpt?: string; unread?: boolean | undefined } = {}) => ({ id: "t", appliedSeq: 10, latestAnswerExcerpt: "Done.", ...patch });
const pos = { t: { seq: 10, excerpt: "Done." } };

describe("thread read state", () => {
  it("without a host flag: unread only when a new answer arrived after the last read here", () => {
    expect(isThreadUnread(card(), null, pos)).toBe(false);
    expect(isThreadUnread(card({ appliedSeq: 11 }), null, pos)).toBe(false); // a rename or pin
    expect(isThreadUnread(card({ appliedSeq: 12, latestAnswerExcerpt: "New answer." }), null, pos)).toBe(true);
    expect(isThreadUnread(card({ id: "u" }), null, pos)).toBe(false); // never read here
  });
  it("a host flag counts once anything happened after the read here, also for an identical answer", () => {
    expect(isThreadUnread(card({ unread: true }), null, {})).toBe(true);
    expect(isThreadUnread(card({ unread: true }), null, pos)).toBe(false); // read here at this very position
    expect(isThreadUnread(card({ unread: true, appliedSeq: 14 }), null, pos)).toBe(true); // same excerpt, newer answer
  });
  it("the open thread is never unread", () => {
    expect(isThreadUnread(card({ unread: true }), "t", {})).toBe(false);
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

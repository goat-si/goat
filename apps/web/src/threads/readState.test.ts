import { describe, expect, it } from "vitest";
import { isThreadUnread } from "./readState.ts";

const card = (patch: { id?: string; latestAnswerExcerpt?: string; unread?: boolean | undefined } = {}) => ({ id: "t", latestAnswerExcerpt: "Done.", ...patch });

describe("thread read state", () => {
  it("without a host flag: unread only when a new answer arrived after the last read here", () => {
    const read = { t: "Done." };
    expect(isThreadUnread(card(), null, read)).toBe(false);
    expect(isThreadUnread(card({ unread: undefined }), null, read)).toBe(false); // a rename or pin: still read
    expect(isThreadUnread(card({ latestAnswerExcerpt: "New answer." }), null, read)).toBe(true);
    expect(isThreadUnread(card({ id: "u" }), null, read)).toBe(false); // never read here: not unread
  });
  it("a host flag counts unless this client read the thread with no new answer since", () => {
    expect(isThreadUnread(card({ unread: true }), null, {})).toBe(true);
    expect(isThreadUnread(card({ unread: true }), null, { t: "Done." })).toBe(false);
    expect(isThreadUnread(card({ unread: true, latestAnswerExcerpt: "Newer." }), null, { t: "Done." })).toBe(true);
  });
  it("the open thread is never unread", () => {
    expect(isThreadUnread(card({ unread: true }), "t", {})).toBe(false);
  });
});

// Shared vectors with the phones: crates/goat2-client-core/tests/thread_reads_golden.rs runs the same file through
// shows_unread.
import { describe, expect, it } from "vitest";
import vectors from "../../../../crates/goat2-client-core/tests/fixtures/thread-reads.json";
import { isThreadUnread } from "./readState.ts";

describe("a thread with a read that waits, as the phones show it", () => {
  it.each(vectors.cases)("$name", ({ unread, appliedSeq, seq, shown }) => {
    const positions = seq === null ? {} : { a: { seq, excerpt: "" } };
    expect(isThreadUnread({ id: "a", unread, appliedSeq, latestAnswerExcerpt: "x" }, null, { positions, firstSeen: {}, hostReadState: true })).toBe(shown);
  });
});

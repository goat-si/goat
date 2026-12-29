import { describe, expect, it } from "vitest";

import { parsePrWatchWake } from "./prWatchWake.ts";

// The exact texts goat2-host-core core/pr_watch.rs and core/pr_watch/batch.rs send.
const PROGRESS_NOTE =
  "Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox.";
const BATCH_NOTE =
  "Look into each item and act on it as your task requires. These PRs stay linked and watched, so do not link, watch, or list them again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch for each watched PR first so the thread returns to their inbox.";
const url = (n: number) => `https://github.com/goat-si/goat/pull/${n}`;
const merged = (n: number) => `Pull request #${n} (${url(n)}) was merged, so GOAT stopped watching it.`;
const update = (n: number, lines: string[]) =>
  `Update on pull request #${n} (${url(n)}), which GOAT is watching for you:\n${lines.join("\n")}`;
const batch = (parts: string[], note = true) =>
  `Updates on ${parts.length} pull requests GOAT is watching for you, oldest first:\n\n${parts.join("\n\n")}${note ? `\n\n${BATCH_NOTE}` : ""}`;

describe("parsePrWatchWake", () => {
  it("keeps a multi-line comment and its link together", () => {
    const text = `${update(5, ["- 2 new comments:", "  - alice: first line", "", "second line https://x.test/c1", "  - carol: approved"])}\n\n${PROGRESS_NOTE}`;
    expect(parsePrWatchWake(text)?.items[0]?.events[0]).toEqual({
      kind: "comment",
      count: 2,
      details: [
        { text: "alice: first line\n\nsecond line", url: "https://x.test/c1" },
        { text: "carol: approved" },
      ],
      earlier: false,
    });
  });

  it("parses Windows line endings", () => {
    expect(parsePrWatchWake(batch([merged(1), merged(2)]).replaceAll("\n", "\r\n"))?.items).toHaveLength(2);
  });

  it("leaves people's own messages alone", () => {
    for (const text of [
      "",
      "Please look at pull request #12",
      `Can you check this? ${merged(3)}`,
      "Updates on 2 pull requests GOAT is watching for you, oldest first:\n\nnothing here",
      "Update on pull request #4 (u), which GOAT is watching for you:",
    ]) {
      expect(parsePrWatchWake(text)).toBeNull();
    }
  });
});

describe("parsePrWatchWake keeps other people's text opaque (review A-Gate, C-Gate)", () => {

  it("keeps a comment's own list and link inside the comment", () => {
    const text = `${update(5, ["- 1 new comment:", "  - alice: Please fix:", "- the parser", "  - the tests", "- All of it https://x.test/c1", "- The branch now conflicts with goat2."])}\n\n${PROGRESS_NOTE}`;
    const item = parsePrWatchWake(text)?.items[0];
    expect(item?.events.map((event) => event.kind)).toEqual(["comment", "conflict"]);
    expect(item?.events[0]?.details).toEqual([
      { text: "alice: Please fix:\n- the parser\n  - the tests\n- All of it", url: "https://x.test/c1" },
    ]);
  });

  it("does not stop at the closing note quoted inside a comment", () => {
    const quoted = "Look into each item and act on it as your task requires.";
    const text = `${update(5, ["- 1 new comment:", `  - alice: the bot said "${quoted}"`, "- All 1 check passed."])}\n\n${PROGRESS_NOTE}`;
    const item = parsePrWatchWake(text)?.items[0];
    expect(item?.events.map((event) => event.kind)).toEqual(["comment", "checks_passed"]);
    expect(item?.events[0]?.details[0]?.text).toContain(quoted);
  });

  it("starts a second comment only while the announced count allows it", () => {
    const text = update(5, ["- 2 new comments:", "  - alice: one", "  - bob: two", "  - carol: still bob's list"]);
    expect(parsePrWatchWake(text)?.items[0]?.events[0]?.details.map((d) => d.text)).toEqual([
      "alice: one",
      "bob: two\n  - carol: still bob's list",
    ]);
  });
});

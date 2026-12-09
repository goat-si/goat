import { describe, expect, it } from "vitest";

import { parsePrWatchWake, summarizePrWatchWake } from "./prWatchWake.ts";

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
  it("reads a merged pull request", () => {
    const wake = parsePrWatchWake(merged(4833));
    expect(wake?.items).toEqual([
      {
        number: 4833,
        url: url(4833),
        status: "merged",
        events: [],
        stoppedWatching: true,
      },
    ]);
    expect(summarizePrWatchWake(wake!)).toEqual({ kind: "single", item: wake!.items[0] });
  });

  it("reads a closed pull request with retained context", () => {
    const text = `Pull request #12 (${url(12)}) was closed, so GOAT stopped watching it.\n- Earlier watch events retained as context:\n- 1 new comment:\n  - bob: looks good ${url(12)}#c1`;
    const item = parsePrWatchWake(text)?.items[0];
    expect(item?.status).toBe("closed");
    expect(item?.events).toEqual([
      {
        kind: "comment",
        count: 1,
        details: [{ text: "bob: looks good", url: `${url(12)}#c1` }],
        earlier: true,
      },
    ]);
  });

  it("reads passed checks and drops the agent instructions", () => {
    const text = `${update(4856, ["- All 25 checks passed on 1a2b3c4."])}\n\n${PROGRESS_NOTE}`;
    const wake = parsePrWatchWake(text);
    expect(wake?.items).toEqual([
      {
        number: 4856,
        url: url(4856),
        status: "checks_passed",
        events: [{ kind: "checks_passed", count: 25, commit: "1a2b3c4", details: [], earlier: false }],
        stoppedWatching: false,
      },
    ]);
    expect(JSON.stringify(wake)).not.toContain("Look into each item");
  });

  it("reads failed checks with their links", () => {
    const text = `${update(7, [
      "- Checks failed on abcdef1:",
      "  - Rust / test (required) https://github.com/goat-si/goat/actions/runs/1",
      "  - lint (advisory)",
    ])}\n\n${PROGRESS_NOTE}`;
    const item = parsePrWatchWake(text)?.items[0];
    expect(item?.status).toBe("checks_failed");
    expect(item?.events[0]).toEqual({
      kind: "checks_failed",
      count: 2,
      commit: "abcdef1",
      details: [
        { text: "Rust / test (required)", url: "https://github.com/goat-si/goat/actions/runs/1" },
        { text: "lint (advisory)" },
      ],
      earlier: false,
    });
  });

  it("reads conflicts, rebases, approvals, queue removals and missing checks", () => {
    const text = `${update(9, [
      "- It was removed from the merge queue without merging: checks failed.",
      "- 2 workflow runs are awaiting approval.",
      "- The branch now conflicts with goat2.",
      "- No checks have reported on 1234567 after 16 minutes. None may be configured to run on this change.",
    ])}\n\n${PROGRESS_NOTE}`;
    const item = parsePrWatchWake(text)?.items[0];
    expect(item?.status).toBe("conflict");
    expect(item?.events.map((event) => [event.kind, event.count, event.base])).toEqual([
      ["queue_removed", undefined, undefined],
      ["approval", 2, undefined],
      ["conflict", undefined, "goat2"],
      ["no_checks", 16, undefined],
    ]);
    const rebase = parsePrWatchWake(update(9, ["- The branch requires a rebase onto main."]));
    expect(rebase?.items[0]?.events[0]).toMatchObject({ kind: "rebase", base: "main" });
  });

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

  it("marks a watch that stopped after comment-only updates", () => {
    const text = `${update(5, ["- 1 new comment:", "  - bot: hi"])}\n\nGOAT stopped watching after 10 comment-only updates in a row. Call goat_pull_request_watch to watch it again.`;
    const item = parsePrWatchWake(text)?.items[0];
    expect(item?.stoppedWatching).toBe(true);
    expect(item?.events[0]?.details).toEqual([{ text: "bot: hi" }]);
  });

  it("reads a batch of merged pull requests without splitting around the links", () => {
    const wake = parsePrWatchWake(batch([4833, 4844, 4849, 4854].map(merged), false));
    expect(wake?.items.map((item) => [item.number, item.url, item.status])).toEqual([
      [4833, url(4833), "merged"],
      [4844, url(4844), "merged"],
      [4849, url(4849), "merged"],
      [4854, url(4854), "merged"],
    ]);
    expect(summarizePrWatchWake(wake!)).toEqual({
      kind: "batch",
      total: 4,
      groups: [{ status: "merged", numbers: [4833, 4844, 4849, 4854] }],
    });
  });

  it("groups a mixed batch and drops the shared closing note", () => {
    const parts = [
      ...[1, 2, 3, 4, 5].map(merged),
      update(4856, ["- All 3 checks passed."]),
    ];
    const wake = parsePrWatchWake(batch(parts));
    expect(summarizePrWatchWake(wake!)).toEqual({
      kind: "batch",
      total: 6,
      groups: [
        { status: "merged", numbers: [1, 2, 3, 4, 5] },
        { status: "checks_passed", numbers: [4856] },
      ],
    });
    expect(JSON.stringify(wake)).not.toMatch(/Look into each item|hand the work back/);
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
  const readFailed = (n: number) =>
    `GOAT stopped watching pull request #${n} (${url(n)}) because it failed to read it from the host 8 times in a row. Check it yourself, and call goat_pull_request_watch only if it is still open.`;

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

  it("shows a merge queue reason, also over several lines", () => {
    const text = update(9, ["- It was removed from the merge queue without merging: checks failed", "on the second try."]);
    expect(parsePrWatchWake(text)?.items[0]?.events[0]).toEqual({
      kind: "queue_removed",
      details: [{ text: "checks failed\non the second try" }],
      earlier: false,
    });
    expect(parsePrWatchWake(update(9, ["- It was removed from the merge queue without merging."]))?.items[0]?.events[0]?.details).toEqual([]);
  });

  it("keeps required checks, minutes without checks and any commit case", () => {
    expect(parsePrWatchWake(update(1, ["- All 3 required checks passed on ABCDEF1."]))?.items[0]?.events[0]).toMatchObject({
      kind: "checks_passed",
      count: 3,
      required: true,
      commit: "ABCDEF1",
    });
    expect(parsePrWatchWake(update(1, ["- Checks failed:", "  - a (required status unknown)"]))?.items[0]?.events[0]).toMatchObject({ kind: "checks_failed", count: 1 });
    expect(parsePrWatchWake(update(1, ["- 1 workflow run is awaiting approval."]))?.items[0]?.events[0]).toMatchObject({ kind: "approval", count: 1 });
    expect(
      parsePrWatchWake(update(1, ["- No checks have reported after 15 minutes. None may be configured to run on this change."]))?.items[0]?.events[0],
    ).toMatchObject({ kind: "no_checks", count: 15 });
  });

  it("reads the stop after repeated read failures, alone and after a waiting update", () => {
    expect(parsePrWatchWake(readFailed(3))?.items).toEqual([
      { number: 3, url: url(3), status: "stopped", events: [], stoppedWatching: true },
    ]);
    const after = parsePrWatchWake(`${update(3, ["- 1 new comment:", "  - bob: hi https://x.test/c"])}\n\n${readFailed(3)}`);
    expect(after?.items).toHaveLength(1);
    expect(after?.items[0]).toMatchObject({ status: "comment", stoppedWatching: true });
    expect(after?.items[0]?.events[0]?.details).toEqual([{ text: "bob: hi", url: "https://x.test/c" }]);
    expect(parsePrWatchWake(batch([merged(1), readFailed(2)]))?.items.map((item) => item.status)).toEqual(["merged", "stopped"]);
  });

  it("keeps the omitted-context line as an earlier event", () => {
    const text = `Pull request #12 (${url(12)}) was merged, so GOAT stopped watching it.\n- Earlier watch events retained as context:\n- Earlier retained watch events were omitted after reaching the limit.`;
    expect(parsePrWatchWake(text)?.items[0]?.events).toEqual([
      { kind: "other", text: "Earlier retained watch events were omitted after reaching the limit.", details: [], earlier: true },
    ]);
  });
});

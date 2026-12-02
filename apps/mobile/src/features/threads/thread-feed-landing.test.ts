import { MessageId, RunId, ScheduledTaskId, ThreadId } from "@goat/contracts";
import { expect, it } from "vite-plus/test";
import type { ThreadFeedRow } from "./pending-thread-feed";
import {
  feedHasLanded,
  feedHeaderHidden,
  feedLoadingOverlayLabel,
  nextAutoLoadEarlierPageKey,
  resolveMessageSizeBucket,
  resolveThreadFeedItemType,
  shouldAutoLoadEarlierHistory,
} from "./thread-feed-landing";

it("keeps a nonempty feed header hidden until its list is laid out", () => {
  expect(feedHeaderHidden(true, false)).toBe(true);
  expect(feedHeaderHidden(true, true)).toBe(false);
  expect(feedHeaderHidden(false, false)).toBe(false);
});

it("waits for actual end landing while allowing explicit jumps and manual scrolling", () => {
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 500, followsEnd: true, jumping: false }),
  ).toBe(false);
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 9, followsEnd: true, jumping: false }),
  ).toBe(false);
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 8, followsEnd: true, jumping: false }),
  ).toBe(true);
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 2, followsEnd: true, jumping: false }),
  ).toBe(true);
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 500, followsEnd: false, jumping: false }),
  ).toBe(true);
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 500, followsEnd: true, jumping: true }),
  ).toBe(true);
  expect(
    feedHasLanded({ loaded: false, distanceFromEnd: 0, followsEnd: true, jumping: false }),
  ).toBe(false);
});

it("does not reveal a feed before its viewport and content have been measured", () => {
  expect(
    feedHasLanded({
      loaded: true,
      distanceFromEnd: 0,
      followsEnd: true,
      jumping: false,
      measured: false,
    }),
  ).toBe(false);
});

it("shows a loading overlay instead of a blank screen during loading or settling", () => {
  expect(
    feedLoadingOverlayLabel({
      presentationKind: "loading",
      queuedCount: 0,
      settling: false,
    }),
  ).toBe("Loading messages…");
  expect(
    feedLoadingOverlayLabel({
      presentationKind: "ready",
      queuedCount: 0,
      settling: true,
    }),
  ).toBe("Loading messages…");
  expect(
    feedLoadingOverlayLabel({
      presentationKind: "ready",
      queuedCount: 0,
      settling: false,
    }),
  ).toBeNull();
  expect(
    feedLoadingOverlayLabel({
      presentationKind: "loading",
      queuedCount: 1,
      settling: false,
    }),
  ).toBeNull();
});

it("auto-loads earlier history only after landing when the user scrolls near the top", () => {
  expect(
    shouldAutoLoadEarlierHistory({
      settling: false,
      listLoaded: true,
      followsEnd: false,
      hasMoreHistory: true,
      loading: false,
      hasError: false,
      userScrolling: true,
      autoLoadArmed: true,
      distanceFromTop: 120,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(true);
  // Never fires during initial settling or while following the bottom
  expect(
    shouldAutoLoadEarlierHistory({
      settling: true,
      listLoaded: true,
      followsEnd: false,
      hasMoreHistory: true,
      loading: false,
      hasError: false,
      userScrolling: true,
      autoLoadArmed: true,
      distanceFromTop: 0,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(false);
  expect(
    shouldAutoLoadEarlierHistory({
      settling: false,
      listLoaded: true,
      followsEnd: true,
      hasMoreHistory: true,
      loading: false,
      hasError: false,
      userScrolling: true,
      autoLoadArmed: true,
      distanceFromTop: 0,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(false);
  // Pauses on error or in-flight load
  expect(
    shouldAutoLoadEarlierHistory({
      settling: false,
      listLoaded: true,
      followsEnd: false,
      hasMoreHistory: true,
      loading: false,
      hasError: true,
      userScrolling: true,
      autoLoadArmed: true,
      distanceFromTop: 0,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(false);
  // Does not cascade on programmatic/MVCP scroll events or after the current drag already triggered a load
  expect(
    shouldAutoLoadEarlierHistory({
      settling: false,
      listLoaded: true,
      followsEnd: false,
      hasMoreHistory: true,
      loading: false,
      hasError: false,
      userScrolling: false,
      autoLoadArmed: true,
      distanceFromTop: 0,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(false);
  expect(
    shouldAutoLoadEarlierHistory({
      settling: false,
      listLoaded: true,
      followsEnd: false,
      hasMoreHistory: true,
      loading: false,
      hasError: false,
      userScrolling: true,
      autoLoadArmed: false,
      distanceFromTop: 0,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(false);
});

it("keys auto-load deduplication by thread and history cursor across folded pages and thread switches", () => {
  const base = {
    feedLength: 12,
    hasMoreHistory: true,
    loading: false,
    hasError: false,
    userScrolling: true,
    autoLoadArmed: true,
    settling: false,
    listLoaded: true,
    followsEnd: false,
    distanceFromTop: 40,
    contentLength: 1800,
    scrollLength: 800,
  };

  const first = nextAutoLoadEarlierPageKey({
    ...base,
    lastTriggeredKey: null,
    threadKey: "env:thread-1",
    cursor: "cursor-a",
  });
  expect(first).toBe("env:thread-1:cursor-a");
  // Duplicate scroll event for same cursor does not fire again.
  expect(
    nextAutoLoadEarlierPageKey({
      ...base,
      lastTriggeredKey: first,
      threadKey: "env:thread-1",
      cursor: "cursor-a",
    }),
  ).toBeNull();
  // Advanced cursor does not auto-chain while disarmed after page 1 completes.
  expect(
    nextAutoLoadEarlierPageKey({
      ...base,
      autoLoadArmed: false,
      lastTriggeredKey: first,
      threadKey: "env:thread-1",
      cursor: "cursor-b",
    }),
  ).toBeNull();
  // Advanced cursor fires once a fresh armed drag occurs, even if folded rows left feedLength unchanged.
  const second = nextAutoLoadEarlierPageKey({
    ...base,
    lastTriggeredKey: first,
    threadKey: "env:thread-1",
    cursor: "cursor-b",
  });
  expect(second).toBe("env:thread-1:cursor-b");
  // Switching to another thread with the same feedLength still auto-loads.
  expect(
    nextAutoLoadEarlierPageKey({
      ...base,
      lastTriggeredKey: second,
      threadKey: "env:thread-2",
      cursor: "cursor-b",
    }),
  ).toBe("env:thread-2:cursor-b");
});

it("buckets messages by size and appends the bucket to message item types only", () => {
  expect(resolveMessageSizeBucket("")).toBe("s");
  expect(resolveMessageSizeBucket("Done! Fixed the layout.")).toBe("s");
  expect(resolveMessageSizeBucket("x".repeat(250))).toBe("m");
  expect(resolveMessageSizeBucket("Here is a snippet:\n```ts\nconst x = 1;\n```")).toBe("m");
  expect(
    resolveMessageSizeBucket("| Col A | Col B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n| 5 | 6 |"),
  ).toBe("l");
  expect(resolveMessageSizeBucket("line\n".repeat(45))).toBe("xl");
  expect(resolveMessageSizeBucket("a".repeat(2_500))).toBe("xl");

  const makeMessage = (
    overrides: Omit<
      Partial<Extract<ThreadFeedRow, { readonly type: "message" }>["message"]>,
      "id" | "role" | "text"
    > & {
      readonly id: string;
      readonly role: "user" | "assistant";
      readonly text: string;
    },
  ): Extract<ThreadFeedRow, { readonly type: "message" }> => ({
    type: "message",
    id: overrides.id,
    createdAt: "2026-06-20T00:00:00.000Z",
    message: {
      attachments: [],
      runId: RunId.make("run-1"),
      streaming: false,
      visibility: "local",
      sourceThreadId: ThreadId.make("thread-1"),
      createdAt: "2026-06-20T00:00:00.000Z",
      updatedAt: "2026-06-20T00:00:00.000Z",
      ...overrides,
      id: MessageId.make(overrides.id),
    },
  });

  const terminalIds = new Set(["assistant-final"]);
  expect(
    resolveThreadFeedItemType(
      makeMessage({ id: "assistant-final", role: "assistant", text: "a".repeat(2_500) }),
      terminalIds,
    ),
  ).toBe("message:assistant:xl");
  expect(
    resolveThreadFeedItemType(
      makeMessage({ id: "assistant-mid", role: "assistant", text: "Working on it." }),
      terminalIds,
    ),
  ).toBe("message:assistant-progress:s");
  expect(
    resolveThreadFeedItemType(
      makeMessage({ id: "user-short", role: "user", text: "Ship it" }),
      terminalIds,
    ),
  ).toBe("message:user:s");
  expect(
    resolveThreadFeedItemType(
      makeMessage({
        id: "agent-msg",
        role: "user",
        text: "x".repeat(300),
        createdBy: "agent",
        senderThreadId: ThreadId.make("sender-1"),
      }),
      terminalIds,
    ),
  ).toBe("message:agent:m");
  expect(
    resolveThreadFeedItemType(
      makeMessage({
        id: "auto-msg",
        role: "user",
        text: "line\n".repeat(16),
        scheduledTaskId: ScheduledTaskId.make("task-1"),
      }),
      terminalIds,
    ),
  ).toBe("message:automation:l");
  expect(
    resolveThreadFeedItemType(
      makeMessage({ id: "compact-cmd", role: "user", text: "/compact" }),
      terminalIds,
    ),
  ).toBe("message:compaction");
  expect(
    resolveThreadFeedItemType(
      {
        type: "pending-fold",
        id: "pending-fold:1",
        createdAt: "2026-06-20T00:00:00.000Z",
        messageId: "m-1",
      },
      terminalIds,
    ),
  ).toBe("run-fold");
  expect(
    resolveThreadFeedItemType(
      {
        type: "thinking",
        id: "thinking",
        createdAt: "2026-06-20T00:00:00.000Z",
        runId: RunId.make("run-1"),
      },
      terminalIds,
    ),
  ).toBe("thinking");
});

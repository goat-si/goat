import { describe, expect, it } from "vite-plus/test";
import type { FeedRow } from "../../../modules/goat-thread-feed";
// The reference reducer only: the package index also loads the native view.
import {
  applyRowBatch,
  emptyFeedState,
  type FeedState,
} from "../../../modules/goat-thread-feed/src/reducer.ts";

import type { ThreadFeedRow } from "./pending-thread-feed";
import {
  mapThreadFeedRows,
  activityExpandsNatively,
  nativeThreadFeedBlocker,
  overlayLiveTexts,
  planRowBatch,
  supportsNativeThreadFeed,
  type NativeRowMapperContext,
} from "./threadFeedNativeRowMapper";

const context: NativeRowMapperContext = {
  labels: { thinking: "Thinking", changedFiles: (count) => count + " files" },
  expandedWorkRows: {},
};

function message(
  id: string,
  role: "user" | "assistant",
  text: string,
  extra: Record<string, unknown> = {},
): ThreadFeedRow {
  return {
    type: "message",
    id,
    createdAt: "2026-12-12T00:00:00.000Z",
    message: { id, role, text, attachments: [], runId: null, streaming: false, ...extra },
    ...("entry" in extra ? (extra.entry as object) : {}),
  } as unknown as ThreadFeedRow;
}

function entry(value: Record<string, unknown>): ThreadFeedRow {
  return { createdAt: "2026-12-12T00:00:00.000Z", runId: null, ...value } as unknown as ThreadFeedRow;
}

function activity(id: string, summary: string, extra: Record<string, unknown> = {}) {
  return { id, summary, detail: null, status: null, lifecycleStatus: "completed", live: false, ...extra };
}

function apply(state: FeedState, batch: ReturnType<typeof planRowBatch>): FeedState {
  if (batch === null) return state;
  const outcome = applyRowBatch(state, batch);
  expect(outcome.result).toMatchObject({ accepted: true });
  return outcome.state;
}

describe("mapThreadFeedRows", () => {
  it("maps messages, work rows, folds, thinking and sent messages to native rows", () => {
    const rows = mapThreadFeedRows(
      [
        message("u1", "user", "Fix the stream"),
        entry({
          type: "activity-group",
          id: "g1",
          activities: [
            activity("a1", "Read stream.rs", { detail: "fn resume() {}" }),
            activity("a2", "cargo test", { status: "failure", lifecycleStatus: "failed" }),
            activity("a3", "cargo build", { live: true, lifecycleStatus: "inProgress" }),
          ],
        }),
        entry({
          type: "work-toggle",
          id: "wt1",
          groupId: "g1",
          hiddenCount: 3,
          expanded: false,
          summary: "Ran 3 commands",
          hasFailure: true,
          live: false,
          lineCounts: { additions: 12, deletions: 3 },
        }),
        entry({ type: "run-fold", id: "rf1", runId: "run_1", label: "Worked for 2m", expanded: true }),
        message("m1", "assistant", "Done.", { streaming: true }),
        entry({ type: "thinking", id: "live-activity-row" }),
        entry({ type: "sent-message", id: "s1", text: "Sent to Updater lane" }),
      ],
      { ...context, expandedWorkRows: { a1: true } },
    );
    expect(rows).toEqual([
      { id: "u1", kind: "user", text: { base: 0, value: "Fix the stream" } },
      { id: "a1", kind: "tool", title: "Read stream.rs", status: "done", collapsed: false, output: { base: 0, value: "fn resume() {}" } },
      { id: "a2", kind: "tool", title: "cargo test", status: "failed", collapsed: true, output: { base: 0, value: "" } },
      { id: "a3", kind: "tool", title: "cargo build", status: "running", collapsed: true, output: { base: 0, value: "" } },
      { id: "wt1", kind: "tool", title: "Ran 3 commands", status: "failed", collapsed: true, summary: "+12 −3", output: { base: 0, value: "" } },
      { id: "rf1", kind: "tool", title: "Worked for 2m", status: "done", collapsed: false, output: { base: 0, value: "" } },
      { id: "m1", kind: "assistant", text: { base: 0, value: "Done." }, streaming: true },
      { id: "live-activity-row", kind: "reasoning", label: "Thinking", collapsed: true, text: { base: 0, value: "" } },
      { id: "s1", kind: "status", tone: "info", text: { base: 0, value: "Sent to Updater lane" } },
    ]);
  });

  it("marks queued user messages pending and adds a diff row for a turn's checkpoint", () => {
    const queued = { ...message("u2", "user", "Also push"), pendingMessage: { messageId: "u2" } } as ThreadFeedRow;
    const withCheckpoint = {
      ...message("m2", "assistant", "Pushed."),
      checkpointSummary: {
        runId: "run_2",
        status: "ready",
        files: [
          { path: "src/stream.rs", kind: "modified", additions: 10, deletions: 2 },
          { path: "src/lib.rs", kind: "modified", additions: 2, deletions: 1 },
        ],
      },
    } as unknown as ThreadFeedRow;
    expect(mapThreadFeedRows([queued, withCheckpoint], context)).toEqual([
      { id: "u2", kind: "user", text: { base: 0, value: "Also push" }, pending: true },
      { id: "m2", kind: "assistant", text: { base: 0, value: "Pushed." } },
      { id: "m2:diff", kind: "diff", path: "2 files", additions: 12, deletions: 3, turnId: "run_2" },
    ]);
  });
});

describe("activityExpandsNatively", () => {
  it("expands plain text detail natively; calls, diffs, searches, images and fetched output need the RN row", () => {
    const plain = { ...activity("a", "Note"), canExpand: true, fetchesDetail: false, projectedItem: { item: { type: "mcp_tool_call" } } };
    expect(activityExpandsNatively(plain as never)).toBe(true);
    expect(activityExpandsNatively({ ...plain, fetchesDetail: true } as never)).toBe(false);
    for (const type of ["command_execution", "file_change", "dynamic_tool", "file_search", "web_search", "reasoning"]) {
      expect(activityExpandsNatively({ ...plain, projectedItem: { item: { type } } } as never), type).toBe(false);
    }
  });
});

describe("supportsNativeThreadFeed", () => {
  it("refuses windows holding rows the native feed cannot draw yet", () => {
    expect(supportsNativeThreadFeed([message("u1", "user", "hi"), message("m1", "assistant", "ok")])).toBe(true);
    for (const row of [
      entry({ type: "html-render", id: "h1" }),
      entry({ type: "mcp-app", id: "x1" }),
      entry({ type: "viewed-images", id: "v1", images: [] }),
      entry({ type: "pending-fold", id: "pf1", messageId: "u1" }),
      entry({ type: "guest-pending", id: "gp1", guestName: "Guest", message: {} }),
      message("u3", "user", "see image", { attachments: [{ type: "image" }] }),
    ]) {
      expect(supportsNativeThreadFeed([message("u1", "user", "hi"), row])).toBe(false);
    }
  });

  it("keeps the RN feed for cards and message presentations with their own actions", () => {
    const special = (itemType: string) =>
      entry({ type: "activity-group", id: "g-" + itemType, activities: [{ ...activity("a", "x"), projectedItem: { item: { type: itemType } } }] });
    for (const itemType of ["compaction", "handoff", "secret_request", "human_handoff"]) {
      expect(nativeThreadFeedBlocker([special(itemType)])).toBe("activity:" + itemType);
    }
    expect(nativeThreadFeedBlocker([special("command_execution")])).toBeNull();
    const failedError = entry({
      type: "activity-group",
      id: "g-error",
      activities: [{ ...activity("e", "Usage limit"), projectedItem: { item: { type: "error", status: "failed" } } }],
    });
    expect(nativeThreadFeedBlocker([failedError])).toBe("activity:error");
    // Child threads, proposed plans, prominent items and answered questions have their own RN cards and actions.
    const group = (id: string, activities: ReadonlyArray<Record<string, unknown>>) =>
      entry({ type: "activity-group", id, activities });
    const withItem = (type: string, extra: Record<string, unknown> = {}) => ({
      ...activity("x-" + type, type),
      projectedItem: { item: { type } },
      workEntry: {},
      ...extra,
    });
    expect(nativeThreadFeedBlocker([group("g-sub", [withItem("subagent"), withItem("subagent")])])).toBe("activity:subagent");
    expect(nativeThreadFeedBlocker([group("g-plan", [withItem("proposed_plan")])])).toBe("activity:proposed_plan");
    expect(nativeThreadFeedBlocker([group("g-fork", [withItem("mcp_tool_call"), withItem("fork", { prominent: true })])])).toBe("activity:prominent");
    expect(nativeThreadFeedBlocker([group("g-q", [withItem("mcp_tool_call", { workEntry: { questionAnswer: {} } })])])).toBe("activity:question");
    expect(nativeThreadFeedBlocker([group("g-plain", [withItem("mcp_tool_call"), withItem("command_execution")])])).toBeNull();
    expect(nativeThreadFeedBlocker([message("u1", "user", "/compact")])).toBe("compaction-command");
    expect(nativeThreadFeedBlocker([message("u1", "user", "wake", { createdBy: "system" })])).toBe("system-message");
    expect(nativeThreadFeedBlocker([message("u1", "user", "from a lane", { createdBy: "agent" })])).toBe("attributed-message");
    expect(nativeThreadFeedBlocker([message("u1", "user", "go", { inputIntent: "steer" })])).toBe("intent-badge");
    expect(nativeThreadFeedBlocker([message("u1", "user", "<review_comment>x</review_comment>")])).toBe("review-comment");
    const opening = message("u1", "user", "start");
    expect(nativeThreadFeedBlocker([opening])).toBeNull();
    expect(nativeThreadFeedBlocker([opening], { workflowOpeningMessageId: "u1" })).toBe("workflow-opening");
    expect(nativeThreadFeedBlocker([opening])).toBeNull();
    const queued = { ...message("u2", "user", "later"), pendingMessage: { messageId: "u2" } } as ThreadFeedRow;
    expect(nativeThreadFeedBlocker([queued])).toBeNull();
  });

  it("draws the RN message footers: time or Pending, copy, edit for queued, copy and fork for a settled turn", () => {
    const footers = {
      formatTime: (iso: string) => "t:" + iso.slice(11, 16),
      terminalAssistantIds: new Set(["m1", "m3"]),
      unsettledRunId: "run_3",
      failedRunIds: new Set<never>(),
      turnCopyTextByTerminalId: new Map<string, string>(),
      forkableIds: new Set(["m1"]),
      editableIds: new Set(["u2"]),
      statusBadge: (_message: unknown, showMeta: boolean) => (showMeta ? null : null),
      labels: { copy: "Copy", read: "Read", edit: "Edit", fork: "Fork", pending: "Pending" },
    };
    const queued = { ...message("u2", "user", "later"), pendingMessage: { messageId: "u2" } } as ThreadFeedRow;
    const rows = mapThreadFeedRows(
      [
        message("u1", "user", "hi", { createdAt: "2026-12-12T10:42:00.000Z" }),
        message("m1", "assistant", "done", { runId: "run_1", updatedAt: "2026-12-12T10:43:00.000Z" }),
        message("m2", "assistant", "step", { runId: "run_2", updatedAt: "2026-12-12T10:44:00.000Z" }),
        message("m3", "assistant", "working", { runId: "run_3", updatedAt: "2026-12-12T10:45:00.000Z" }),
        queued,
      ],
      { ...context, footers },
    );
    const sameEntry = message("m1", "assistant", "done", { runId: "run_1", updatedAt: "2026-12-12T10:43:00.000Z" });
    const before = mapThreadFeedRows([sameEntry], { ...context, footers });
    expect(mapThreadFeedRows([sameEntry], { ...context, footers })[0]).toBe(before[0]);
    const changed = mapThreadFeedRows([sameEntry], {
      ...context, footers: { ...footers, forkableIds: new Set(), formatTime: () => "11:00" },
    });
    expect(changed[0]).toMatchObject({ meta: "11:00", actions: [{ id: "copy" }] });
    const copy = { id: "copy", label: "Copy", symbol: "doc.on.doc" };
    expect(rows.map((row) => ({ id: row.id, meta: "meta" in row ? row.meta : undefined, actions: "actions" in row ? row.actions : undefined }))).toEqual([
      { id: "u1", meta: "t:10:42", actions: [copy] },
      { id: "m1", meta: "t:10:43", actions: [copy, { id: "fork", label: "Fork", symbol: "arrow.triangle.branch" }] },
      { id: "m2", meta: undefined, actions: undefined },
      { id: "m3", meta: undefined, actions: undefined },
      { id: "u2", meta: "Pending", actions: [{ id: "edit", label: "Edit", symbol: "pencil" }, copy] },
    ]);
  });
});

describe("overlayLiveTexts", () => {
  it("streams a reply's live text as one appendText while the presented rows hold still", () => {
    const user: FeedRow = { id: "u1", kind: "user", text: { base: 0, value: "hi" } };
    const reply: FeedRow = { id: "m1", kind: "assistant", text: { base: 0, value: "" }, streaming: true };
    const base = [user, reply];
    const first = overlayLiveTexts(base, new Map([["m1", "Hel"]]));
    const second = overlayLiveTexts(base, new Map([["m1", "Hello"]]));
    expect(first[0]).toBe(user);
    expect(planRowBatch(first, second, 4)?.ops).toEqual([
      { op: "appendText", id: "m1", lane: "text", offset: 3, text: "lo", base: 0 },
    ]);
    // A settled reply (no longer streaming) keeps the presented text.
    const settled: FeedRow = { id: "m1", kind: "assistant", text: { base: 0, value: "Hello!" } };
    expect(overlayLiveTexts([user, settled], new Map([["m1", "Hel"]]))[1]).toBe(settled);
  });
});

describe("planRowBatch", () => {
  const user: FeedRow = { id: "u1", kind: "user", text: { base: 0, value: "hi" } };
  const reply = (value: string): FeedRow => ({ id: "m1", kind: "assistant", text: { base: 0, value }, streaming: true });

  it("opens with a resetWindow and sends nothing for unchanged rows", () => {
    expect(planRowBatch([], [user], 0)).toEqual({
      fromRevision: 0,
      revision: 1,
      hasMore: false,
      ops: [{ op: "resetWindow", rows: [user] }],
    });
    expect(planRowBatch([user, reply("a")], [user, reply("a")], 4)).toBeNull();
  });

  it("streams a growing reply as exactly one appendText in UTF-16 units", () => {
    const batch = planRowBatch([user, reply("Hi 👋")], [user, reply("Hi 👋 there")], 7);
    expect(batch).toEqual({
      fromRevision: 7,
      revision: 8,
      hasMore: false,
      ops: [{ op: "appendText", id: "m1", lane: "text", offset: 5, text: " there", base: 0 }],
    });
  });

  it("replaces a lane whose new text does not extend the held text", () => {
    const batch = planRowBatch([user, reply("Draft one")], [user, reply("Final")], 2);
    expect(batch?.ops).toEqual([{ op: "replaceText", id: "m1", lane: "text", base: 0, text: "Final" }]);
  });

  it("resets the window when a kept row changes kind, order or loses a lane", () => {
    const separator: FeedRow = { id: "m1", kind: "separator", label: "Today" };
    expect(planRowBatch([user, reply("a")], [user, separator], 3)?.ops[0]?.op).toBe("resetWindow");
    expect(planRowBatch([user, reply("a")], [reply("a"), user], 3)?.ops[0]?.op).toBe("resetWindow");
    const bare = { id: "m1", kind: "assistant" } as FeedRow;
    expect(planRowBatch([user, reply("a")], [user, bare], 3)?.ops[0]?.op).toBe("resetWindow");
  });

  it("sends a lane that appears empty, so the native row holds it too", () => {
    const bare = { id: "m1", kind: "assistant" } as FeedRow;
    const empty: FeedRow = { id: "m1", kind: "assistant", text: { base: 0, value: "" } };
    expect(planRowBatch([user, bare], [user, empty], 3)?.ops).toEqual([
      { op: "replaceText", id: "m1", lane: "text", base: 0, text: "" },
    ]);
  });

  it("updates changed fields without resending held text", () => {
    const done: FeedRow = { id: "m1", kind: "assistant", text: { base: 0, value: "a" } };
    expect(planRowBatch([user, reply("a")], [user, done], 3)?.ops).toEqual([
      { op: "updateItem", row: { id: "m1", kind: "assistant" } },
    ]);
  });

  it("produces batches the reference reducer accepts and that land on the mapped rows", () => {
    let seed = 20261212;
    const random = () => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return seed / 2147483648;
    };
    const pick = <T,>(items: ReadonlyArray<T>): T => items[Math.floor(random() * items.length)]!;
    const texts = ["", "a", "ab", "abc 👋", "abc 👋 more", "x", "한글 텍스트", "한글 텍스트 계속"];
    const makeRow = (id: string): FeedRow => {
      switch (pick(["user", "assistant", "tool", "status", "separator"] as const)) {
        case "user":
          return { id, kind: "user", text: { base: 0, value: pick(texts) } };
        case "assistant":
          return { id, kind: "assistant", text: { base: 0, value: pick(texts) }, streaming: random() < 0.5 };
        case "tool":
          return { id, kind: "tool", title: pick(["Read", "Run"]), status: pick(["running", "done"] as const), collapsed: random() < 0.5, output: { base: 0, value: pick(texts) } };
        case "status":
          return { id, kind: "status", tone: "info", text: { base: 0, value: pick(texts) } };
        case "separator":
          return { id, kind: "separator", label: pick(["Today", "Yesterday"]) };
      }
    };
    const grow = (row: FeedRow): FeedRow => {
      const lane = row.kind === "tool" ? "output" : "text";
      const held = row[lane];
      if (held === undefined) return row;
      return { ...row, [lane]: { base: 0, value: held.value + pick(["!", " 👋", "가"]) } } as FeedRow;
    };
    let state = emptyFeedState();
    let held: ReadonlyArray<FeedRow> = [];
    let next: FeedRow[] = [];
    let counter = 0;
    for (let step = 0; step < 400; step += 1) {
      const action = random();
      if (action < 0.25 || next.length === 0) next.splice(Math.floor(random() * (next.length + 1)), 0, makeRow("r" + counter++));
      else if (action < 0.35) next.splice(Math.floor(random() * next.length), 1);
      else if (action < 0.7) {
        const at = Math.floor(random() * next.length);
        next[at] = grow(next[at]!);
      } else if (action < 0.8) {
        const at = Math.floor(random() * next.length);
        next[at] = { ...makeRow(next[at]!.id) };
      } else if (action < 0.85 && next.length > 1) {
        next.reverse();
      }
      const target = [...next];
      state = apply(state, planRowBatch(held, target, state.revision));
      expect(state.rows).toEqual(target);
      held = target;
    }
  });
});

it("reuses history while diffing 15 text appends and 15 tool completions", () => {
  const history = Array.from({ length: 110 }, (_, i) => [
    message("u" + i, "user", "Question " + i),
    message("a" + i, "assistant", "Completed answer " + i),
  ]).flat();
  const project = (i: number) => mapThreadFeedRows([
    ...history,
    entry({ type: "activity-group", id: "work", activities: Array.from({ length: i }, (_, k) =>
      activity("tool" + k, "Completed " + k)) }),
    message("tail", "assistant", "x".repeat(i), { streaming: true }),
  ], context);
  let held = project(0);
  let state = apply(emptyFeedState(), planRowBatch([], held, 0));
  let rebuilt = 0;
  for (let i = 1; i <= 15; i++) {
    const next = project(i);
    rebuilt += history.filter((_, index) => next[index] !== held[index]).length;
    const batch = planRowBatch(held, next, state.revision);
    expect(batch?.ops.map((op) => op.op)).toEqual(["insert", "appendText"]);
    state = apply(state, batch);
    held = next;
  }
  expect(state.rows).toEqual(held);
  expect(rebuilt).toBe(0);
});

describe("long-thread streaming & diffing regressions", () => {
  it("reuses unchanged non-message rows across projections while invalidating on expanded/label/id/detail changes", () => {
    let dynamicDetail = "first detail";
    const dynamicActivity = activity("act-dyn", "Run check", {
      detail: "short",
      getFullDetail: () => dynamicDetail,
    });
    const staticActivity = activity("act-static", "Read file", { detail: "const x = 1;" });
    const group = entry({
      type: "activity-group",
      id: "grp-1",
      activities: [staticActivity, dynamicActivity],
    });
    const toggle = entry({
      type: "work-toggle",
      id: "wt-1",
      groupId: "grp-1",
      hiddenCount: 2,
      expanded: false,
      summary: "Ran 2 commands",
      hasFailure: false,
      live: false,
      lineCounts: { additions: 4, deletions: 1 },
    });
    const fold = entry({ type: "run-fold", id: "rf-1", runId: "run_1", label: "Worked for 5s", expanded: false });
    const thinking = entry({ type: "thinking", id: "live-activity-row" });
    const sent = entry({ type: "sent-message", id: "sent-1", text: "Sent note" });
    const checkpoint = {
      runId: "run_1",
      status: "ready",
      files: [
        { path: "a.ts", kind: "modified", additions: 3, deletions: 1 },
        { path: "b.ts", kind: "modified", additions: 2, deletions: 0 },
      ],
    };
    const msgWithDiff = { ...message("m-diff", "assistant", "Done"), checkpointSummary: checkpoint } as unknown as ThreadFeedRow;
    const window = [group, toggle, fold, thinking, sent, msgWithDiff];

    const first = mapThreadFeedRows(window, context);
    const second = mapThreadFeedRows(window, context);
    expect(second).toHaveLength(first.length);
    for (let i = 0; i < first.length; i += 1) {
      expect(second[i], `row ${i} (${first[i]!.id}) should keep identity`).toBe(first[i]);
    }

    // Expanding dynamicActivity must call getFullDetail and rebuild only that row.
    const expanded = mapThreadFeedRows(window, { ...context, expandedWorkRows: { "act-dyn": true } });
    expect(expanded[0]).toBe(first[0]);
    expect(expanded[1]).not.toBe(first[1]);
    expect(expanded[1]).toMatchObject({ id: "act-dyn", collapsed: false, output: { base: 0, value: "first detail" } });

    // Dynamic getFullDetail change must invalidate the expanded cached row.
    dynamicDetail = "updated detail";
    const expandedUpdated = mapThreadFeedRows(window, { ...context, expandedWorkRows: { "act-dyn": true } });
    expect(expandedUpdated[1]).toMatchObject({ id: "act-dyn", collapsed: false, output: { base: 0, value: "updated detail" } });

    // Localized label changes invalidate thinking and multi-file diff rows.
    const relabeled = mapThreadFeedRows(window, {
      ...context,
      labels: { thinking: "생각 중", changedFiles: (count) => `${count}개 파일` },
    });
    expect(relabeled[4]).toMatchObject({ id: "live-activity-row", label: "생각 중" });
    expect(relabeled[7]).toMatchObject({ id: "m-diff:diff", path: "2개 파일" });

    // Moving the same checkpointSummary onto another entry must update the diff row id.
    const movedDiffEntry = { ...fold, checkpointSummary: checkpoint } as unknown as ThreadFeedRow;
    const moved = mapThreadFeedRows([movedDiffEntry], context);
    expect(moved[1]).toMatchObject({ id: "rf-1:diff", path: "2 files", additions: 5, deletions: 1, turnId: "run_1" });
  });

  it("overlayLiveTexts returns the same array reference when no streaming assistant text changed", () => {
    const rows: ReadonlyArray<FeedRow> = [
      { id: "u1", kind: "user", text: { base: 0, value: "hi" } },
      { id: "m1", kind: "assistant", text: { base: 0, value: "Hello" }, streaming: true },
    ];
    expect(overlayLiveTexts(rows, new Map([["m1", "Hello"]]))).toBe(rows);
    expect(overlayLiveTexts(rows, new Map([["other", "Hello"]]))).toBe(rows);
  });

  it("planRowBatch detects reorders even when row IDs contain NUL characters", () => {
    const a: FeedRow = { id: "a\u0000a", kind: "user", text: { base: 0, value: "1" } };
    const b: FeedRow = { id: "a", kind: "user", text: { base: 0, value: "2" } };
    const batch = planRowBatch([a, b], [b, a], 1);
    expect(batch?.ops).toEqual([{ op: "resetWindow", rows: [b, a] }]);
  });

  it("planRowBatch compares nested PlanRow item text fields while ignoring top-level lanes", () => {
    const before: FeedRow = {
      id: "plan-1",
      kind: "plan",
      title: "Steps",
      items: [{ text: "Step A", state: "pending" }],
    };
    const after: FeedRow = {
      id: "plan-1",
      kind: "plan",
      title: "Steps",
      items: [{ text: "Step B", state: "pending" }],
    };
    const batch = planRowBatch([before], [after], 2);
    expect(batch?.ops).toEqual([{ op: "updateItem", row: after }]);
  });
});

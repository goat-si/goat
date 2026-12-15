import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { EnvironmentId, ThreadId, type GoatBotEventSubject } from "@goat2/contracts";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import type { FeedRow, RowBatch } from "../../../modules/goat-thread-feed/src/contract.ts";
import { applyRowBatch, emptyFeedState, type FeedState } from "../../../modules/goat-thread-feed/src/reducer.ts";
import defaultThemeVariables from "../../../generated-uniwind-default-theme-variables.json";
import { themeColorWithAlpha } from "../../lib/mobileTheme";
import { goatBotFileRouteParams, goatBotMarkdownLinkTarget } from "./goatBotMarkdownLinks";
import {
  dispatchGoatBotNativeEvent,
  goatBotFeedOps,
  GoatBotFeedBatcher,
  createNativeChatMapper,
  goatBotNativeAnswerId,
  goatBotNativeFeedFallback,
  goatBotNativeFeedTheme,
  goatBotNativeFeedViewAvailable,
  goatBotNativeFilesId,
  goatBotNativeRowsValid,
  goatBotTaskStatus,
  mapGoatBotNativeRows,
  type GoatBotNativeRowCache,
  type GoatBotNativeHandlers,
  type GoatBotNativeMapInput,
} from "./goatBotNativeRowMapper";
import type { GoatBotChatItem } from "./GoatBotUnreadMarker";

const at = "2026-12-12T03:00:00.000Z";
const nowMs = Date.parse("2026-12-12T04:00:00.000Z");
const environmentId = EnvironmentId.make("env-1");

const group = { firstInGroup: true, groupPosition: "single" } as const;
const bot = (id: string, text: string, extra: Record<string, unknown> = {}) =>
  ({ kind: "bot", id, text, createdAt: at, tone: "reply", proactive: false, replyTo: null, options: [], ...group, ...extra }) as GoatBotRow;
const user = (id: string, text: string, extra: Record<string, unknown> = {}) =>
  ({ kind: "user", id, sendKey: null, requestKey: null, text, createdAt: at, delivery: { state: "sent" }, showReceipt: false, ...group, ...extra }) as GoatBotRow;
const event = (id: string, text: string, extra: Record<string, unknown> = {}) =>
  ({ kind: "event", id, text, createdAt: at, ...group, ...extra }) as GoatBotRow;
const routine: GoatBotEventSubject = { kind: "routine", id: "rt_1", name: "Daily brief" } as GoatBotEventSubject;

const labels = {
  newMessages: "New",
  contextCleared: "Context cleared",
  botSessionReset: "Bot session reset",
  accept: "Accept",
  dismiss: "Dismiss",
  artifact: "Artifact",
  formatTime: () => "12:00",
};

function input(items: ReadonlyArray<GoatBotChatItem>, extra: Partial<GoatBotNativeMapInput> = {}): GoatBotNativeMapInput {
  return {
    items,
    liveText: new Map(),
    streaming: new Set(),
    captions: new Map(),
    settledProposals: new Set(),
    opensEvent: () => true,
    now: () => nowMs,
    labels,
    ...extra,
  };
}

const proposal = (status: "pending" | "accepted", expiresAt = "2026-12-13T00:00:00.000Z") => ({
  proposalId: "prop_1",
  expiresAt,
  status,
  fields: { name: "Scout", avatar: "🦊", purpose: "Watches PRs", why: "You asked twice", instructions: "Check CI" },
});

/** Applies batches like the native feed does (the module's reference reducer), failing on any refusal. */
function replay(state: FeedState, batch: RowBatch | null): FeedState {
  if (batch === null) return state;
  const { state: next, result } = applyRowBatch(state, batch);
  if (!result.accepted) throw new Error("refused: " + JSON.stringify(result));
  return next;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("mapGoatBotNativeRows", () => {
  it.each([
    ["| a | b |\n| - | - |\n| 1 | 2 |", "table"],
    ["```live-html\n<p>hi</p>\n```", "live-visual"],
    ["![example](https://example.com/a.png)", "markdown-media"],
  ])("rechecks a live reply that grows into %s", (rich, reason) => {
    const project = createNativeChatMapper();
    const stable = input([user("u", "Hello"), bot("b", "")], { streaming: new Set(["b"]) });
    const frame = (text: string) => project({ ...stable, liveText: new Map([["b", text]]) });
    const first = frame("Hi");
    const next = frame("Hi there");
    expect(next.rows[0]).toBe(first.rows[0]);
    expect(next.rows.at(-1)?.text?.value).toBe("Hi there");
    expect(first.rows.at(-1)?.text?.value).toBe("Hi");
    expect(frame("Hi there\n\n" + rich).fallback).toBe(reason);
  });

  it("keeps attachments, docked rows and event actions current during streaming", () => {
    for (const earlier of [
      user("doc", "read", { attachments: [{ id: "f", type: "file", name: "notes.pdf" }] }),
      user("failed", "retry", { delivery: { state: "failed" } }),
      event("e", "Paused Daily brief", { subject: routine }),
    ]) {
      const project = createNativeChatMapper();
      const stable = input([earlier, bot("b", "")], { streaming: new Set(["b"]) });
      project({ ...stable, liveText: new Map([["b", "draft"]]) });
      const frame = { ...stable, liveText: new Map([["b", "updated"]]), opensEvent: () => false };
      expect(project(frame)).toEqual({ ...mapGoatBotNativeRows(frame), fallback: null });
    }
  });

  it("rechecks every affected row when a source changes or live text stops", () => {
    const project = createNativeChatMapper();
    const items = [bot("a", "first"), bot("b", "second")];
    const stable = input(items, { streaming: new Set(["b"]) });
    for (const liveText of [
      new Map([["b", "draft"]]),
      new Map([["b", "draft 2"]]),
      new Map([["a", "first edit"], ["b", "draft 3"]]),
      new Map([["b", "draft 4"]]),
      new Map<string, string>(),
    ]) {
      const frame = { ...stable, liveText };
      expect(project(frame)).toEqual({ ...mapGoatBotNativeRows(frame), fallback: null });
    }
  });

  it("returns the previous window itself when a render brings no new row input", () => {
    const project = createNativeChatMapper();
    const items = [user("u", "Hello"), event("e", "Paused Daily brief", { subject: routine }), bot("b", "")];
    const stable = input(items, { streaming: new Set(["b"]), opensEvent: () => false });
    const first = project({ ...stable, liveText: new Map([["b", "Hi"]]) });
    // A rebuilt live text map and label object with the same contents, as each feed render makes them.
    const same = project({ ...stable, liveText: new Map([["b", "Hi"]]), labels: { ...labels } });
    expect(same).toBe(first);
    const grown = project({ ...stable, liveText: new Map([["b", "Hi there"]]) });
    expect(grown).not.toBe(first);
    expect(grown.rows.at(-1)?.text?.value).toBe("Hi there");
    expect(grown.rows[0]).toBe(first.rows[0]);
    // Every input the rows read still remaps: whether an event opens, a settled proposal, captions and labels.
    const opens = project({ ...stable, liveText: new Map([["b", "Hi there"]]), opensEvent: () => true });
    expect(opens.rows[1]).toMatchObject({ kind: "botActivity", id: "e" });
    const captioned = project({ ...stable, liveText: new Map([["b", "Hi there"]]), opensEvent: () => true, captions: new Map([["b", "Model B"]]) });
    expect(captioned.rows.at(-1)).toMatchObject({ model: "Model B" });
    const relabeled = project({ ...stable, items: [bot("n", "x"), { kind: "unread", id: "unread-divider", count: 1 }], labels: { ...labels, newMessages: "Neu" } });
    expect(relabeled.rows.at(-1)).toMatchObject({ kind: "separator", label: "Neu" });
    const idle = input(items);
    const settled = project(idle);
    expect(project({ ...idle, liveText: new Map() })).toBe(settled);
    expect(project({ ...idle, settledProposals: new Set(["prop_1"]) })).not.toBe(settled);
  });

  it("remaps every row for new labels or a new time format, then streams the next token as one row", () => {
    const korean = { ...labels, contextCleared: "컨텍스트 지움", botSessionReset: "봇 세션 초기화", artifact: "결과물", formatTime: () => "오후 12:00" };
    // Same items while the reply streams (the held window) and while the chat is idle (the item cache).
    const streamingItems: GoatBotChatItem[] = [{ kind: "day", id: "d", at }, user("u", "Hello"), bot("b", "")];
    const project = createNativeChatMapper();
    const stable = input(streamingItems, { streaming: new Set(["b"]) });
    project({ ...stable, liveText: new Map([["b", "Hi"]]) });
    const held = project({ ...stable, liveText: new Map([["b", "Hi there"]]) });
    expect(held.rows[1]).toMatchObject({ timestamp: "12:00" });
    const relabeled = project({ ...stable, liveText: new Map([["b", "Hi there"]]), labels: korean });
    expect(relabeled.rows.slice(0, 2)).toEqual([
      { kind: "separator", id: "d", label: "Today 오후 12:00" },
      { kind: "user", id: "u", text: { base: 0, value: "Hello" }, timestamp: "오후 12:00" },
    ]);
    const next = project({ ...stable, liveText: new Map([["b", "Hi there!"]]), labels: { ...korean } });
    expect(next.rows.slice(0, 2)).toEqual(relabeled.rows.slice(0, 2));
    next.rows.slice(0, -1).forEach((row, i) => expect(row).toBe(relabeled.rows[i]));
    expect(next.rows.at(-1)?.text?.value).toBe("Hi there!");
    const batcher = new GoatBotFeedBatcher();
    batcher.next(held.rows);
    batcher.accepted();
    expect(batcher.next(relabeled.rows)?.ops.map((op) => op.op)).toEqual(["updateItem", "updateItem"]);
    batcher.accepted();
    expect(batcher.next(next.rows)?.ops).toEqual([{ op: "appendText", id: "b", lane: "text", offset: 8, text: "!", base: 0 }]);

    const idleItems: GoatBotChatItem[] = [
      user("u", "Hello"),
      event("session_cleared:1", "cleared"),
      { kind: "artifact", id: "a1", createdAt: at, artifact: { artifactId: "art_1", title: null, version: 1 }, ...group } as GoatBotRow,
    ];
    const drawnWords = (row: FeedRow) =>
      row.kind === "separator" ? row.label : row.kind === "artifact" ? row.title : row.kind === "user" ? row.timestamp : undefined;
    const idle = createNativeChatMapper();
    expect(idle(input(idleItems)).rows.map(drawnWords))
      .toEqual(["12:00", "Context cleared", "Artifact"]);
    expect(idle(input(idleItems, { labels: korean })).rows.map(drawnWords))
      .toEqual(["오후 12:00", "컨텍스트 지움", "결과물"]);
  });

  it("uses source ids for live overrides even when two different render keys share an id", () => {
    const project = createNativeChatMapper();
    const items = [bot("shared", "", { renderKey: "r:0" }), bot("shared", "", { renderKey: "r:1" })];
    const stable = input(items, { streaming: new Set(["shared"]) });
    for (const text of ["start", "updated"]) {
      const mapped = project({ ...stable, liveText: new Map([["shared", text]]) });
      expect(mapped.rows.map((row) => row.text?.value)).toEqual([text, text]);
    }
  });

  it("maps every GOAT Bot row kind to its native row", () => {
    const items: GoatBotChatItem[] = [
      { kind: "day", id: "day-1", at },
      user("u1", "Hi there", { attachments: [{ id: "f1", type: "file", name: "notes.pdf" }] }),
      user("u2", "Still sending", { sendKey: "k2", delivery: { state: "sending" } }),
      { kind: "unread", id: "unread-divider", count: 2 },
      bot("b1", "Here is **the** plan", { replyTo: "Hi there" }),
      bot("b2", "Pick one", { choices: ["A", "B"], answer: "A", answerIndex: 0, answeredAt: at }),
      bot("b3", "It failed", { tone: "failure" }),
      { kind: "artifact", id: "a1", createdAt: at, artifact: { artifactId: "art_1", title: "Report", version: 3 }, ...group } as GoatBotRow,
      event("session_cleared:bot_session_reset:1", "reset"),
      event("e1", "Bot proposal", { botProposal: proposal("pending") }),
      event("e2", "Paused Daily brief", { subject: routine }),
      event("e3", "Renamed to Scout"),
    ];
    const mapped = mapGoatBotNativeRows(input(items, { captions: new Map([["b1", "Opus 5.5 · mac-studio"]]) }));
    expect(mapped.rows).toEqual([
      { kind: "separator", id: "day-1", label: "Today 12:00" },
      { kind: "user", id: "u1", text: { base: 0, value: "Hi there" }, timestamp: "12:00" },
      { kind: "media", id: goatBotNativeFilesId("u1"), items: [{ id: "f1", kind: "file", label: "notes.pdf" }] },
      { kind: "user", id: "u2", text: { base: 0, value: "Still sending" }, pending: true, timestamp: "12:00" },
      { kind: "separator", id: "unread-divider", label: "New" },
      { kind: "assistant", id: "b1", text: { base: 0, value: "> Hi there\n\nHere is **the** plan" }, model: "Opus 5.5 · mac-studio" },
      { kind: "assistant", id: "b2", text: { base: 0, value: "Pick one" } },
      { kind: "user", id: goatBotNativeAnswerId("b2"), text: { base: 0, value: "A" }, timestamp: "12:00" },
      { kind: "status", id: "b3", tone: "danger", text: { base: 0, value: "It failed" } },
      { kind: "artifact", id: "a1", artifactId: "art_1", title: "Report" },
      { kind: "separator", id: "session_cleared:bot_session_reset:1", label: "Bot session reset" },
      {
        kind: "approval",
        id: "e1",
        requestId: "prop_1",
        title: "🦊 Scout",
        detail: "Watches PRs\n\nYou asked twice\n\nCheck CI",
        decisions: ["accept", "decline"],
        labels: ["Accept", "Dismiss"],
      },
      { kind: "botActivity", id: "e2", threadId: "rt_1", title: "Paused Daily brief", status: "done" },
      { kind: "status", id: "e3", tone: "info", text: { base: 0, value: "Renamed to Scout" } },
    ]);
    expect([...mapped.actions]).toEqual([
      ["a1", { kind: "artifact", artifactId: "art_1", version: 3 }],
      ["e1", { kind: "proposal", proposalId: "prop_1", open: true, expiresAt: "2026-12-13T00:00:00.000Z" }],
      ["e2", { kind: "event", subject: routine }],
    ]);
    // Every row passes the native schema: one resetWindow of them is accepted.
    expect(goatBotNativeRowsValid(mapped.rows)).toBe(true);
    expect(replay(emptyFeedState(), new GoatBotFeedBatcher().next(mapped.rows)).rows).toEqual(mapped.rows);
  });

  it("reuses the row objects of items that did not change, so a token touches one row", () => {
    const cache: GoatBotNativeRowCache = new WeakMap();
    const history = [user("u1", "Hello"), event("e1", "p", { botProposal: proposal("pending") }), bot("b9", "", { renderKey: "run-reply:r:0" })];
    const first = mapGoatBotNativeRows(input(history, { liveText: new Map([["b9", "Hel"]]), streaming: new Set(["b9"]) }), cache);
    const second = mapGoatBotNativeRows(input(history, { liveText: new Map([["b9", "Hello"]]), streaming: new Set(["b9"]) }), cache);
    expect(second.rows[0]).toBe(first.rows[0]);
    expect(second.rows[1]).toBe(first.rows[1]);
    expect(second.rows[2]).not.toBe(first.rows[2]);
    // A proposal settled on this screen maps again.
    const settled = mapGoatBotNativeRows(
      input(history, { liveText: new Map([["b9", "Hello"]]), streaming: new Set(["b9"]), settledProposals: new Set(["prop_1"]) }),
      cache,
    );
    expect(settled.rows[1]).toMatchObject({ resolved: true });
    expect(goatBotFeedOps(second.rows, settled.rows)).toEqual([{ op: "updateItem", row: settled.rows[1] }]);
  });

  it("keeps a reply's live text, streaming state and list key", () => {
    const row = bot("item-7", "", { renderKey: "run-reply:r1:0" });
    const mapped = mapGoatBotNativeRows(
      input([row], { liveText: new Map([["item-7", "Partial ans"]]), streaming: new Set(["item-7"]) }),
    );
    expect(mapped.rows).toEqual([
      { kind: "assistant", id: "run-reply:r1:0", text: { base: 0, value: "Partial ans" }, streaming: true },
    ]);
  });

  it("closes a proposal that is settled here, resolved or expired", () => {
    const rowsFor = (extra: Partial<GoatBotNativeMapInput>, card = proposal("pending")) =>
      mapGoatBotNativeRows(input([event("e1", "p", { botProposal: card })], extra)).rows[0];
    expect(rowsFor({})).not.toHaveProperty("resolved");
    expect(rowsFor({ settledProposals: new Set(["prop_1"]) })).toMatchObject({ resolved: true });
    expect(rowsFor({}, proposal("accepted"))).toMatchObject({ resolved: true });
    expect(rowsFor({}, proposal("pending", "2026-12-12T03:59:00.000Z"))).toMatchObject({ resolved: true });
  });

  it("leaves an event line plain when the screen cannot open its subject", () => {
    const rows = mapGoatBotNativeRows(input([event("e2", "Paused Daily brief", { subject: routine })], { opensEvent: () => false })).rows;
    expect(rows).toEqual([{ kind: "status", id: "e2", tone: "info", text: { base: 0, value: "Paused Daily brief" } }]);
  });

  it("leaves open questions and failed sends to their RN rows under the list", () => {
    const mapped = mapGoatBotNativeRows(
      input([
        user("u1", "lost", { delivery: { state: "failed", clientKey: "k" } }),
        bot("b1", "Which?", { options: ["A", "B"] }),
        bot("b2", "Answered", { choices: ["A"], answer: "A", answerIndex: 0 }),
      ]),
    );
    expect(mapped.rows.map((row) => row.id)).toEqual(["b2", goatBotNativeAnswerId("b2")]);
  });

  it("does not draw a chat natively when two rows would share an id", () => {
    const mapped = mapGoatBotNativeRows(input([user("u1", "one"), user("u1", "again")]));
    expect(mapped.valid).toBe(false);
    expect(mapGoatBotNativeRows(input([user("u1", "one"), user("u2", "two")])).valid).toBe(true);
  });

  it("reads the clock when an item is first mapped, as an RN row reads it when it mounts", () => {
    const cache: GoatBotNativeRowCache = new WeakMap();
    let clock = Date.parse("2026-12-12T23:00:00.000Z");
    const card = event("e1", "p", { botProposal: proposal("pending", "2026-12-13T00:00:00.000Z") });
    const first = mapGoatBotNativeRows(input([card], { now: () => clock }), cache);
    expect(first.rows[0]).not.toHaveProperty("resolved");
    // A card first seen after it expired is closed.
    clock = Date.parse("2026-12-13T01:00:00.000Z");
    const late = event("e2", "p", { botProposal: proposal("pending", "2026-12-13T00:00:00.000Z") });
    const second = mapGoatBotNativeRows(input([card, late], { now: () => clock }), cache);
    expect(second.rows[0]).toBe(first.rows[0]);
    expect(second.rows[1]).toMatchObject({ resolved: true });
    expect(second.actions.get("e2")).toMatchObject({ open: false });
  });

  it("reads work status the way GoatBotTaskRow colors its dot", () => {
    expect((["active", "attention", "danger", "success", "neutral"] as const).map((tone) => goatBotTaskStatus({ tone }))).toEqual([
      "running",
      "waiting",
      "failed",
      "done",
      "done",
    ]);
  });
});

describe("goatBotNativeFeedFallback", () => {
  it("keeps the RN feed for rows only it draws", () => {
    const task = { kind: "task", id: "t1", createdAt: at, card: {}, ...group } as unknown as GoatBotRow;
    const html = { kind: "html-render", id: "h1", createdAt: at, render: {}, ...group } as unknown as GoatBotRow;
    expect(goatBotNativeFeedFallback([])).toBeNull();
    expect(goatBotNativeFeedFallback([bot("b", "x"), task])).toBe("task");
    expect(goatBotNativeFeedFallback([html])).toBe("html-render");
    expect(goatBotNativeFeedFallback([bot("b", "Look:\n\n```live-html\n<p>hi</p>\n```\n")])).toBe("live-visual");
    expect(goatBotNativeFeedFallback([user("u", "pic", { attachments: [{ id: "i", type: "image", name: "a.png" }] })])).toBe(
      "media-attachment",
    );
    expect(goatBotNativeFeedFallback([user("u", "clip", { attachments: [{ id: "v", type: "file", name: "clip.mov" }] })])).toBe(
      "media-attachment",
    );
    expect(goatBotNativeFeedFallback([bot("b", "| a | b |\n| - | - |\n| 1 | 2 |")])).toBe("table");
    // A visual still streaming is caught from its live text, before the row is committed.
    const streaming = bot("b", "");
    expect(goatBotNativeFeedFallback([streaming])).toBeNull();
    expect(goatBotNativeFeedFallback([streaming], new Map([["b", "Chart:\n\n```chart-json\n{\"a\": 1"]]))).toBe("live-visual");
  });

  it("draws plain chats natively, open questions and failed sends included (their controls dock below)", () => {
    expect(
      goatBotNativeFeedFallback([
        user("u", "doc", { attachments: [{ id: "f", type: "file", name: "notes.pdf" }] }),
        user("u2", "lost", { delivery: { state: "failed", clientKey: "k" } }),
        bot("b", "Which?", { options: ["A", "B"] }),
        event("e", "Renamed"),
      ]),
    ).toBeNull();
  });
});

describe("goatBotNativeFeedViewAvailable", () => {
  it("is true only when the build registered the GoatThreadFeed view", () => {
    vi.stubGlobal("expo", undefined);
    expect(goatBotNativeFeedViewAvailable()).toBe(false);
    const getViewConfig = vi.fn((name: string) => (name === "GoatThreadFeed" ? null : {}));
    vi.stubGlobal("expo", { getViewConfig });
    expect(goatBotNativeFeedViewAvailable()).toBe(false);
    vi.stubGlobal("expo", { getViewConfig: (name: string) => (name === "GoatThreadFeed" ? { validAttributes: {} } : null) });
    expect(goatBotNativeFeedViewAvailable()).toBe(true);
  });
});

describe("GoatBotFeedBatcher", () => {
  const rowsOf = (items: ReadonlyArray<GoatBotChatItem>, extra: Partial<GoatBotNativeMapInput> = {}) =>
    mapGoatBotNativeRows(input(items, extra)).rows;

  it("does not reindex unchanged history on a token or revisit an acknowledged window", () => {
    let idReads = 0;
    let rowReads = 0;
    const history = rowsOf([user("u", "question")])[0]!;
    const held = { ...history, get id() { idReads += 1; return history.id; } };
    const batcher = new GoatBotFeedBatcher();
    batcher.next([held, ...rowsOf([bot("b", "🐐")])]);
    batcher.accepted();
    const rows = new Proxy([held, ...rowsOf([bot("b", "🐐한")])], {
      get(target, key, receiver) {
        rowReads += 1;
        return Reflect.get(target, key, receiver);
      },
    });
    idReads = 0;
    expect(batcher.next(rows)?.ops).toEqual([
      { op: "appendText", id: "b", lane: "text", offset: 2, base: 0, text: "한" },
    ]);
    expect(idReads).toBe(0);
    batcher.accepted();
    rowReads = 0;
    expect(batcher.next(rows)).toBeNull();
    expect(rowReads).toBe(0);
    expect(batcher.revision).toBe(2);
  });

  it("keeps field and text operations together and discards tentative edits on a late mismatch", () => {
    const before = rowsOf([bot("a", "🐐"), bot("b", "old"), user("u", "question")]);
    const after = rowsOf([bot("a", "🐐한"), bot("b", "new"), user("u", "question")], {
      streaming: new Set(["a", "b"]),
    });
    const edits = [
      { op: "updateItem", row: { id: "a", kind: "assistant", streaming: true } },
      { op: "appendText", id: "a", lane: "text", offset: 2, base: 0, text: "한" },
      { op: "updateItem", row: { id: "b", kind: "assistant", streaming: true } },
      { op: "replaceText", id: "b", lane: "text", base: 0, text: "new" },
    ];
    expect(goatBotFeedOps(before, after)).toEqual(edits);
    for (const replacement of [bot("u", "changed kind"), user("v", "new id")]) {
      const inserted = rowsOf([replacement]);
      const next = [...after.slice(0, 2), ...inserted];
      const batcher = new GoatBotFeedBatcher();
      const state = replay(emptyFeedState(), batcher.next(before));
      const batch = batcher.next(next);
      expect(batch?.ops).toEqual([
        { op: "remove", ids: ["u"] }, ...edits, { op: "insert", afterId: "b", rows: inserted },
      ]);
      expect(replay(state, batch).rows).toEqual(next);
    }
  });

  it("streams a reply as text appends only: no window, insert or row update per token", () => {
    const batcher = new GoatBotFeedBatcher();
    const history = [user("u1", "Write a poem"), bot("item-9", "", { renderKey: "run-reply:r:0" })];
    const live = (text: string) => rowsOf(history, { liveText: new Map([["item-9", text]]), streaming: new Set(["item-9"]) });
    let state = replay(emptyFeedState(), batcher.next(live("")));
    let streamed = "";
    const batches: RowBatch[] = [];
    for (let token = 0; token < 200; token += 1) {
      // Mixed widths, including a surrogate pair, so offsets are UTF-16 units.
      streamed += token % 7 === 0 ? "🐐 " : "word" + token + " ";
      const batch = batcher.next(live(streamed));
      if (batch === null) throw new Error("token " + token + " sent nothing");
      batches.push(batch);
      state = replay(state, batch);
    }
    expect(batches).toHaveLength(200);
    expect(batches.every((batch) => batch.ops.length === 1 && batch.ops[0]!.op === "appendText")).toBe(true);
    expect(batches.flatMap((batch) => batch.ops).filter((op) => op.op === "resetWindow")).toHaveLength(0);
    expect(state.rows).toEqual(live(streamed));
    expect(state.revision).toBe(201);
  });

  it("finishes a run's reply in place: the bubble that replaces the stream keeps its row", () => {
    const batcher = new GoatBotFeedBatcher();
    const streaming = rowsOf([bot("item-9", "", { renderKey: "run-reply:r:0" })], {
      liveText: new Map([["item-9", "Done, here it i"]]),
      streaming: new Set(["item-9"]),
    });
    const finished = rowsOf([bot("user-notified:4", "Done, here it is.", { renderKey: "run-reply:r:0" })]);
    let state = replay(emptyFeedState(), batcher.next(streaming));
    const batch = batcher.next(finished)!;
    state = replay(state, batch);
    expect(batch.ops.map((op) => op.op)).toEqual(["updateItem", "appendText"]);
    expect(state.rows).toEqual(finished);
  });

  it("inserts, updates, removes and changes kinds with batches the feed accepts", () => {
    const batcher = new GoatBotFeedBatcher();
    const steps: GoatBotChatItem[][] = [
      [user("u1", "one"), bot("b1", "two")],
      // New rows at the top (earlier history), between and at the end.
      [{ kind: "day", id: "d0", at }, user("u0", "zero"), user("u1", "one"), user("u1b", "one and a half"), bot("b1", "two"), bot("b2", "three")],
      // A send fails, a reply is rewritten, the divider appears, a row goes.
      [{ kind: "day", id: "d0", at }, user("u0", "zero", { delivery: { state: "queued" } }), user("u1", "one"), { kind: "unread", id: "unread-divider", count: 1 }, bot("b1", "rewritten"), bot("b2", "three")],
      // The same id changes kind (a reply turns into a failure line).
      [user("u1", "one"), bot("b1", "rewritten", { tone: "failure" }), bot("b2", "three", { answer: "yes" })],
    ];
    let state = emptyFeedState();
    for (const items of steps) {
      const rows = rowsOf(items);
      const batch = batcher.next(rows);
      state = replay(state, batch);
      expect(state.rows).toEqual(rows);
      if (state.revision > 1) expect(batch!.ops.some((op) => op.op === "resetWindow")).toBe(false);
    }
    expect(batcher.next(rowsOf(steps[3]!))).toBeNull();
  });

  it("sends a whole window when kept rows change order", () => {
    const a = rowsOf([user("u1", "one"), bot("b1", "two")]);
    const b = rowsOf([bot("b1", "two"), user("u1", "one")]);
    expect(goatBotFeedOps(a, b)).toBeNull();
    const batcher = new GoatBotFeedBatcher();
    let state = replay(emptyFeedState(), batcher.next(a));
    const batch = batcher.next(b)!;
    expect(batch.ops).toEqual([{ op: "resetWindow", rows: b }]);
    state = replay(state, batch);
    expect(state.rows).toEqual(b);
  });

  it("resends a window on top of the revision the feed kept after a refusal", () => {
    const batcher = new GoatBotFeedBatcher();
    const first = rowsOf([user("u1", "one")]);
    const state = replay(emptyFeedState(), batcher.next(first));
    const lost = batcher.next(rowsOf([user("u1", "one"), bot("b1", "two")]))!;
    // The native side refuses (for example after a remount it holds revision 0).
    const refusal = applyRowBatch(emptyFeedState(), lost).result;
    expect(refusal.accepted).toBe(false);
    batcher.refused(refusal.revision);
    const rows = rowsOf([user("u1", "one"), bot("b1", "two"), bot("b2", "three")]);
    const retry = batcher.next(rows)!;
    expect(retry).toMatchObject({ fromRevision: 0, revision: 1, ops: [{ op: "resetWindow", rows }] });
    expect(replay(emptyFeedState(), retry).rows).toEqual(rows);
    expect(state.revision).toBe(1);
  });

  it("gives up after whole windows are refused twice in a row, instead of looping", () => {
    const batcher = new GoatBotFeedBatcher();
    const rows = rowsOf([user("u1", "one")]);
    expect(batcher.next(rows)).not.toBeNull();
    batcher.refused(0);
    expect(batcher.gaveUp).toBe(false);
    expect(batcher.next(rows)!.ops[0]!.op).toBe("resetWindow");
    batcher.refused(0);
    expect(batcher.gaveUp).toBe(true);
    expect(batcher.next(rows)).toBeNull();
  });

  it("forgets refusals once a window is taken", () => {
    const batcher = new GoatBotFeedBatcher();
    const rows = rowsOf([user("u1", "one")]);
    batcher.next(rows);
    batcher.refused(0);
    batcher.next(rows);
    batcher.accepted();
    batcher.next(rowsOf([user("u1", "one"), bot("b1", "two")]));
    // An incremental batch refused does not count; the two whole windows after it do.
    batcher.refused(1);
    batcher.next(rows);
    batcher.refused(1);
    expect(batcher.gaveUp).toBe(false);
    batcher.next(rows);
    batcher.refused(1);
    expect(batcher.gaveUp).toBe(true);
  });
});

describe("goatBotNativeFeedTheme", () => {
  const variables = defaultThemeVariables as Record<"light" | "dark", Record<string, string>>;

  for (const scheme of ["light", "dark"] as const) {
    it("draws the " + scheme + " bot chat with its own surfaces", () => {
      const vars = variables[scheme];
      const result = goatBotNativeFeedTheme(vars, 16);
      if (!result.ok) throw new Error(JSON.stringify(result));
      const { theme } = result;
      expect(theme.scheme).toBe(scheme);
      expect(theme.colors.canvas).toBe(vars["--color-screen"]);
      expect(theme.colors.userBubble).toBe(vars["--color-goat-person-message"]);
      expect(theme.colors.userBubbleForeground).toBe(vars["--color-goat-person-message-foreground"]);
      // Pending (dimmed) words are the person bubble's own ink, dimmed, never the thread bubble's (dark on dark in light).
      expect(theme.colors.userBubbleForegroundMuted).toBe(themeColorWithAlpha(vars["--color-goat-person-message-foreground"]!, 0.78));
      expect([theme.colors.statusRunning, theme.colors.statusDone, theme.colors.statusFailed]).toEqual([
        vars["--color-foreground"],
        vars["--color-foreground-muted"],
        vars["--color-danger-foreground"],
      ]);
      expect(theme.colors.mdLink).toBe(vars["--color-md-link"]);
      expect(theme.typography.body.fontSize).toBe(16);
    });
  }

  it("refuses a palette it would have to guess at", () => {
    const { "--color-screen": _screen, ...rest } = variables.light;
    expect(goatBotNativeFeedTheme(rest, 16)).toMatchObject({ ok: false, missing: ["--color-thread-canvas"] });
  });
});

describe("dispatchGoatBotNativeEvent", () => {
  const conversation = ThreadId.make("thr_bot");
  const work = ThreadId.make("thr_work");
  function setup() {
    const calls: Array<[string, unknown]> = [];
    const record =
      (name: string) =>
      (...args: unknown[]) =>
        calls.push([name, args.length === 1 ? args[0] : args]);
    const handlers: GoatBotNativeHandlers = {
      openThread: record("openThread"),
      openExternal: record("openExternal"),
      openFile: record("openFile"),
      openArtifact: record("openArtifact"),
      openEvent: record("openEvent"),
      resolveProposal: record("resolveProposal"),
      copyCode: record("copyCode"),
    };
    const actions = new Map([
      ["a1", { kind: "artifact" as const, artifactId: "art_1", version: 3 }],
      ["e1", { kind: "proposal" as const, proposalId: "prop_1" as never, open: true, expiresAt: "2026-12-13T00:00:00.000Z" }],
      ["e9", { kind: "proposal" as const, proposalId: "prop_9" as never, open: false, expiresAt: "2026-12-11T00:00:00.000Z" }],
      ["e2", { kind: "event" as const, subject: routine }],
      ["t1", { kind: "thread" as const, environmentId, threadId: work }],
    ]);
    const context = { environmentId, threadId: String(conversation), threadRefs: () => [], actions, linkRows: new Set(["b1"]) };
    return { calls, handlers, context };
  }

  it("opens file links in the file viewer of the conversation's machine, as bot Markdown does", () => {
    const { calls, handlers, context } = setup();
    dispatchGoatBotNativeEvent({ name: "onOpenFileLink", payload: { rowId: "b1", path: "/repo/src/app.ts#L12" } }, context, handlers);
    expect(calls).toHaveLength(1);
    const [name, target] = calls[0]!;
    expect(name).toBe("openFile");
    // The same target the RN row's link opens (GoatBotMarkdown.openLink), so the same ThreadFile route.
    expect(target).toEqual(goatBotMarkdownLinkTarget("/repo/src/app.ts#L12", environmentId, [], "thr_bot"));
    expect(goatBotFileRouteParams(target as Parameters<typeof goatBotFileRouteParams>[0])).toMatchObject({
      environmentId: "env-1",
      threadId: "thr_bot",
      line: "12",
    });
  });

  it("opens web pages and refuses other schemes", () => {
    const { calls, handlers, context } = setup();
    dispatchGoatBotNativeEvent({ name: "onOpenLink", payload: { rowId: "b1", url: "https://example.com/a" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onOpenLink", payload: { rowId: "b1", url: "javascript:alert(1)" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onOpenFileLink", payload: { rowId: "b1", path: "data:text/html,hi" } }, context, handlers);
    expect(calls).toEqual([["openExternal", "https://example.com/a"]]);
  });

  it("routes row taps through the action table, never the payload's ids", () => {
    const { calls, handlers, context } = setup();
    dispatchGoatBotNativeEvent({ name: "onOpenArtifact", payload: { rowId: "a1", artifactId: "art_forged" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onOpenThread", payload: { rowId: "t1", threadId: "thr_forged" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onOpenThread", payload: { rowId: "e2", threadId: "rt_1" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onSteer", payload: { rowId: "t1", threadId: "thr_forged" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onOpenThread", payload: { rowId: "unknown", threadId: "thr_work" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onOpenArtifact", payload: { rowId: "t1", artifactId: "art_1" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onOpenThread", payload: { rowId: "a1", threadId: "thr_work" } }, context, handlers);
    expect(calls).toEqual([
      ["openArtifact", { artifactId: "art_1", version: 3 }],
      ["openThread", { environmentId, id: work }],
      ["openEvent", routine],
    ]);
  });

  it("resolves a proposal with accept or dismiss only", () => {
    const { calls, handlers, context } = setup();
    for (const decision of ["accept", "decline", "acceptForSession", "cancel"] as const) {
      dispatchGoatBotNativeEvent({ name: "onApprovalDecision", payload: { rowId: "e1", requestId: "prop_1", decision } }, context, handlers);
    }
    dispatchGoatBotNativeEvent({ name: "onApprovalDecision", payload: { rowId: "a1", requestId: "prop_1", decision: "accept" } }, context, handlers);
    expect(calls).toEqual([
      ["resolveProposal", [expect.objectContaining({ proposalId: "prop_1" }), true]],
      ["resolveProposal", [expect.objectContaining({ proposalId: "prop_1" }), false]],
    ]);
  });

  it("ignores decisions on a proposal that was closed when its row was drawn", () => {
    const { calls, handlers, context } = setup();
    dispatchGoatBotNativeEvent({ name: "onApprovalDecision", payload: { rowId: "e9", requestId: "prop_9", decision: "accept" } }, context, handlers);
    expect(calls).toEqual([]);
  });

  it("opens links only from the bot's words, never from a link the person typed", () => {
    const { calls, handlers, context } = setup();
    dispatchGoatBotNativeEvent({ name: "onOpenLink", payload: { rowId: "u1", url: "https://example.com" } }, context, handlers);
    dispatchGoatBotNativeEvent({ name: "onOpenFileLink", payload: { rowId: "u1", path: "/etc/hosts" } }, context, handlers);
    expect(calls).toEqual([]);
    const mapped = mapGoatBotNativeRows(input([user("u1", "[x](/etc/hosts)"), bot("b1", "ok"), bot("b2", "no", { tone: "failure" })]));
    expect([...mapped.linkRows]).toEqual(["b1", "b2"]);
  });

  it("copies code blocks", () => {
    const { calls, handlers, context } = setup();
    dispatchGoatBotNativeEvent({ name: "onCopyCode", payload: { rowId: "b1", code: "pnpm i" } }, context, handlers);
    expect(calls).toEqual([["copyCode", "pnpm i"]]);
  });
});
describe("quoted replies", () => {
  it("quotes the person's words with link labels only, so nothing they typed opens from the bot's row", () => {
    const rows = mapGoatBotNativeRows(input([bot("b1", "Done.", { replyTo: "see [hosts](/etc/hosts)\nand more" })])).rows;
    expect(rows[0]).toMatchObject({ text: { value: "> see hosts\n> and more\n\nDone." } });
  });
});

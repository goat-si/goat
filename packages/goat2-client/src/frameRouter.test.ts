// Host frame routing core (Part 3 Wave 6A): the folds the web host client's frame dispatcher runs on its maps.
import { describe, expect, it } from "vitest";
import type { AgentCursorSnapshot, HostFrame, StorageCleanupRun, ThreadCard } from "@goat2/contracts-rs";
import type { AgentCursorFrameEvent } from "./clientSharedTypes.ts";
import {
  CLEANUP_RUN_ENDS_KEPT,
  agentCursorEvent,
  cardFrameStep,
  foldBrowserOwnerFrame,
  foldThreadAgentCursor,
  isPreviewSubscribeRefusal,
  previewUnsupported,
  recordCleanupRun,
  scopeFrameThread,
  takeRefusedWatch,
  terminalErrorNotice,
} from "./frameRouter.ts";
import type { BrowserOwnerFrame } from "./threadCommands.ts";
import { threadKey } from "./threadIdentity.ts";
import { TERMINAL_INPUT_OVERFLOW, type FrameOf } from "./wire.ts";

const owner = (sequence: number, extra: Record<string, unknown> = {}) =>
  ({ type: "browser_tab_owner", subId: "s1", threadId: "t", tabId: "tab", sequence, generation: 1, owner: "agent", ...extra }) as unknown as BrowserOwnerFrame;
const card = (id: string, cardSeq: number, extra: Record<string, unknown> = {}): ThreadCard => ({ id, kind: "bot", title: id, status: "running", cardSeq, ...extra }) as unknown as ThreadCard;
const cursor = (threadId: string, targetId: string, phase: string, subId = "s1") =>
  ({ type: "agent_cursor", threadId, subId, snapshot: { phase, identity: { targetId } } as unknown as AgentCursorSnapshot }) as FrameOf<HostFrame, "agent_cursor">;

describe("foldBrowserOwnerFrame", () => {
  it("keeps the newest record per tab of the current subscription and marks the replay ready", () => {
    const owners = new Map<string, Map<string, BrowserOwnerFrame>>();
    const ready = new Map<string, FrameOf<HostFrame, "browser_tab_owners_caught_up">>();
    expect(foldBrowserOwnerFrame(owners, ready, owner(2), "s1")).toBe("notify");
    expect(foldBrowserOwnerFrame(owners, ready, owner(2), "s1")).toBe("drop");
    expect(foldBrowserOwnerFrame(owners, ready, owner(3), "other")).toBe("drop");
    expect(foldBrowserOwnerFrame(owners, ready, owner(4, { machine: { nodeId: "n", name: "n" } }), "s1")).toBe("drop");
    expect(foldBrowserOwnerFrame(owners, ready, owner(0), "s1")).toBe("clear");
    expect(owners.get("t")?.get("tab")?.sequence).toBe(2);
    const caughtUp = { type: "browser_tab_owners_caught_up", subId: "s1", threadId: "u", ownerEpoch: "e1" } as unknown as FrameOf<HostFrame, "browser_tab_owners_caught_up">;
    expect(foldBrowserOwnerFrame(owners, ready, caughtUp, "s1")).toBe("notify");
    expect(owners.get("u")?.size).toBe(0);
    expect(ready.get("u")).toBe(caughtUp);
  });
});

describe("recordCleanupRun", () => {
  it("keeps the last finished runs newest last and the highest run number", () => {
    const ends = new Map<string, StorageCleanupRun>();
    let highest = 0;
    for (let n = 1; n <= CLEANUP_RUN_ENDS_KEPT + 2; n += 1) highest = recordCleanupRun(ends, highest, { runId: "r" + n, number: n, state: "finished" } as unknown as StorageCleanupRun);
    highest = recordCleanupRun(ends, highest, { runId: "live", number: 99, state: "running" } as unknown as StorageCleanupRun);
    expect(highest).toBe(99);
    expect(ends.size).toBe(CLEANUP_RUN_ENDS_KEPT);
    expect([...ends.keys()][0]).toBe("r3");
    expect(ends.has("live")).toBe(false);
  });
});

describe("cardFrameStep", () => {
  it("writes a newer card, drops an older one, and takes every card during a full sync", () => {
    const cards = { a: card("a", 5) };
    expect(cardFrameStep({ type: "card_changed", subId: "c", card: card("a", 3) }, cards, null)).toBeNull();
    expect(cardFrameStep({ type: "card_changed", subId: "c", card: card("a", 6) }, cards, null)).toMatchObject({ key: "a", forgetUnfenced: false });
    const seen = new Set<string>();
    expect(cardFrameStep({ type: "card_changed", subId: "c", card: card("a", 1) }, cards, seen)?.key).toBe("a");
    expect([...seen]).toEqual(["a"]);
  });

  it("stores a fenced card as stopped (failed, nothing waiting) and keys a remote removal by machine", () => {
    const step = cardFrameStep({ type: "card_changed", subId: "c", card: card("f", 1, { fenced: "restart" }) }, {}, null);
    expect(step).toMatchObject({ key: "f", forgetUnfenced: true, card: { status: "failed", needsYou: null } });
    const machine = { nodeId: "n1", name: "Studio" };
    const removed = { type: "card_removed", subId: "c", threadId: "t", machine, cardSeq: 2 } as unknown as FrameOf<HostFrame, "card_removed">;
    expect(cardFrameStep(removed, {}, null)).toEqual({ key: threadKey("t", machine), card: null, forgetUnfenced: true });
  });
});

describe("frame readers", () => {
  it("scopes a remote thread's frame to its machine key", () => {
    const machine = { nodeId: "n1", name: "Studio" };
    const frame = { type: "thread_caught_up", subId: "s", threadId: "t", machine } as unknown as HostFrame;
    expect((scopeFrameThread(frame) as { threadId: string }).threadId).toBe(threadKey("t", machine));
    const local = { type: "thread_caught_up", subId: "s", threadId: "t" } as unknown as HostFrame;
    expect(scopeFrameThread(local)).toBe(local);
    const control = {
      type: "live_view_control_changed",
      machine,
      control: { threadId: "t", surface: "desktop", controller: "you", canOperate: true, generation: 1 },
    } as unknown as HostFrame;
    expect((scopeFrameThread(control) as { control: { threadId: string } }).control.threadId).toBe(threadKey("t", machine));
  });

  it("reads unscoped terminal notices and the input overflow", () => {
    const notice = (message: string, extra: Record<string, unknown> = {}) => ({ type: "error", code: "terminal_error", message, ...extra }) as unknown as HostFrame;
    expect(terminalErrorNotice(notice("term-1" + TERMINAL_INPUT_OVERFLOW))).toEqual({ terminalId: "term-1", overflowed: true });
    expect(terminalErrorNotice(notice("term-1: exited"))).toEqual({ terminalId: "term-1", overflowed: false });
    expect(terminalErrorNotice(notice("no separator"))).toBeNull();
    expect(terminalErrorNotice(notice("term-1: x", { subId: "s" }))).toBeUndefined();
  });

  it("detects an older host's preview subscribe refusal", () => {
    expect(isPreviewSubscribeRefusal({ type: "error", code: "bad_frame", message: "unknown variant subscribe_preview_frames" } as unknown as HostFrame)).toBe(true);
    expect(isPreviewSubscribeRefusal({ type: "error", code: "bad_frame", message: "other", subId: undefined } as unknown as HostFrame)).toBe(false);
    expect(previewUnsupported()).toEqual({ type: "unavailable", reason: "unsupported" });
    expect(previewUnsupported()).not.toBe(previewUnsupported());
  });
});

describe("agent cursors", () => {
  it("keeps visible cursors for the overlay and recency-ordered targets per subscribed thread", () => {
    const last = new Map<string, AgentCursorFrameEvent>();
    const byThread = new Map<string, Map<string, AgentCursorSnapshot>>();
    const moving = cursor("t", "a", "moving");
    expect(agentCursorEvent(moving, last)).toEqual({ threadId: "t", snapshot: moving.snapshot, subId: "s1" });
    expect(last.size).toBe(1);
    expect(foldThreadAgentCursor(byThread, moving, "s1")).toBe(true);
    expect(foldThreadAgentCursor(byThread, moving, "s1")).toBe(false);
    expect(foldThreadAgentCursor(byThread, cursor("t", "b", "acting"), "s1")).toBe(true);
    expect(foldThreadAgentCursor(byThread, cursor("t", "a", "thinking"), "s1")).toBe(true);
    expect([...(byThread.get("t")?.keys() ?? [])]).toEqual(["b", "a"]);
    expect(foldThreadAgentCursor(byThread, cursor("t", "c", "moving", "stale"), "s1")).toBe(false);
    agentCursorEvent(cursor("t", "a", "yielded"), last);
    expect(last.size).toBe(0);
    expect(foldThreadAgentCursor(byThread, cursor("t", "a", "hidden"), "s1")).toBe(true);
    expect(foldThreadAgentCursor(byThread, cursor("t", "b", "hidden"), "s1")).toBe(true);
    expect(byThread.has("t")).toBe(false);
    expect(foldThreadAgentCursor(byThread, cursor("t", "b", "hidden"), "s1")).toBe(false);
  });
});

describe("takeRefusedWatch", () => {
  it("removes the watch and clears its subId only when it still names that subscription", () => {
    const watch = { subId: "w1" as string | null };
    const subs = new Map([["w1", watch]]);
    expect(takeRefusedWatch(subs, "w1")).toBe(watch);
    expect(watch.subId).toBeNull();
    expect(subs.size).toBe(0);
    const moved = { subId: "w3" as string | null };
    expect(takeRefusedWatch(new Map([["w2", moved]]), "w2")?.subId).toBe("w3");
  });
});

it("keeps the previous visible bot answer and activity on a silent update only in the same epoch", () => {
  const old = card("b", 1, { epoch: "e", latestAnswerExcerpt: "Visible", lastActivityAt: "2026-12-24T10:00:00Z", unread: false });
  const update = (epoch: string) => cardFrameStep({type: "card_changed", subId: "s", card: card("b", 2, {
    epoch, status: "idle", latestAnswerExcerpt: "`NO_REPLY`", lastActivityAt: "2026-12-24T11:00:00Z", unread: true,
  })}, { b: old }, null)?.card;
  expect(update("e")).toMatchObject({ latestAnswerExcerpt: "Visible", lastActivityAt: old.lastActivityAt, unread: false, cardSeq: 2, status: "idle" });
  expect(update("new")?.latestAnswerExcerpt).toBe("");
});

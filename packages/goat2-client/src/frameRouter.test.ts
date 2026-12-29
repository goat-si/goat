// Host frame routing core (Part 3 Wave 6A): the folds the web host client's frame dispatcher runs on its maps.
import { describe, expect, it } from "vitest";
import type { HostFrame, ThreadCard } from "@goat2/contracts-rs";
import {
  cardFrameStep,
  foldBrowserOwnerFrame,
  isPreviewSubscribeRefusal,
  previewUnsupported,
  scopeFrameThread,
  takeRefusedWatch,
} from "./frameRouter.ts";
import type { BrowserOwnerFrame } from "./threadCommands.ts";
import { threadKey } from "./threadIdentity.ts";
import type { FrameOf } from "./wire.ts";

const owner = (sequence: number, extra: Record<string, unknown> = {}) =>
  ({ type: "browser_tab_owner", subId: "s1", threadId: "t", tabId: "tab", sequence, generation: 1, owner: "agent", ...extra }) as unknown as BrowserOwnerFrame;
const card = (id: string, cardSeq: number, extra: Record<string, unknown> = {}): ThreadCard => ({ id, kind: "bot", title: id, status: "running", cardSeq, ...extra }) as unknown as ThreadCard;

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

  it("detects an older host's preview subscribe refusal", () => {
    expect(isPreviewSubscribeRefusal({ type: "error", code: "bad_frame", message: "unknown variant subscribe_preview_frames" } as unknown as HostFrame)).toBe(true);
    expect(isPreviewSubscribeRefusal({ type: "error", code: "bad_frame", message: "other", subId: undefined } as unknown as HostFrame)).toBe(false);
    expect(previewUnsupported()).toEqual({ type: "unavailable", reason: "unsupported" });
    expect(previewUnsupported()).not.toBe(previewUnsupported());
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

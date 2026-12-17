// @vitest-environment jsdom
// Quick steer, the hold note and #seq links (Cycle 06): typed drafts survive the popover closing, hold and offline lock
// Send with their note, Ctrl+Enter sends while an IME composition's Enter does not, and an unknown seq reads as
// unavailable.
import { act, createElement, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { BoardMembership, BoardSummary } from "@goat2/contracts-rs";
import type { BoardSource } from "../features/board/boardSource.ts";
import { BoardStore } from "../features/board/boardState.ts";
import { AttentionStrip } from "./AttentionStrip.tsx";
import { BoardSeqLink } from "./BoardSeqLink.tsx";
import { QuickSteerPopover } from "./QuickSteerPopover.tsx";
import "../i18n/groups/board.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const boardId = "brd_owner";
const summary: BoardSummary = { boardId, ownerThreadId: "owner", epoch: "ep", highWater: 4, retainedFromSeq: 2, activeMemberCount: 2, planRevision: 0, tombstoned: false, readOnly: false };
const member: BoardMembership = { memberId: "m1", threadKey: "t-worker", origin: "implicit_child", membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 0, trustPartition: "personal" };

function fakeSource(connection: "open" | "closed") {
  const actions: { action: string; input?: unknown }[] = [];
  const source = {
    getSnapshot: () => ({ connection }),
    subscribeConnection: () => () => {},
    subscribeBoard: () => ({ answer: Promise.resolve({ reqId: "r", ok: true, value: { boardSubscription: { boardId, summary, afterSeq: 4 } } }), close: () => {} }),
    boardAction: vi.fn(async (action: { action: string; input?: { afterSeq?: number } }) => {
      actions.push(action);
      const result =
        action.action === "read" ? { boardId, epoch: "ep", events: [], highWater: 4, retainedFromSeq: 2, nextAfterSeq: 4, more: false }
        : action.action === "members" ? { boardId, members: [member] }
        : action.action === "plan_read" ? { plan: { boardId, revision: 0, outcomes: [] } }
        : { event: { seq: 5 } };
      return { reqId: "r", ok: true, value: { boardAction: { action: action.action, result } } };
    }),
  };
  return { source: source as unknown as BoardSource, actions };
}

async function loadedStore(connection: "open" | "closed") {
  const fake = fakeSource(connection);
  const store = new BoardStore(fake.source, boardId, { releaseGraceMs: 0 });
  const stop = store.subscribe(() => {});
  await act(async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); });
  return { ...fake, store, stop };
}

let cleanup: (() => void) | undefined;
afterEach(() => {
  cleanup?.();
  cleanup = undefined;
  document.body.innerHTML = "";
});

function render(node: ReactElement) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => act(() => root.unmount());
  return { host, root };
}

function type(textarea: HTMLTextAreaElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
  act(() => {
    setter?.call(textarea, value);
    textarea.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function keyDown(target: Element, init: KeyboardEventInit & { keyCode?: number }) {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  if (init.keyCode !== undefined) Object.defineProperty(event, "keyCode", { value: init.keyCode });
  act(() => { target.dispatchEvent(event); });
}

describe("QuickSteerPopover", () => {
  it("keeps typed text when the popover closes and opens again", async () => {
    const { store, stop } = await loadedStore("open");
    const props = { store, member, name: "Worker", onClose: vi.fn() };
    const { host, root } = render(createElement(QuickSteerPopover, props));
    type(host.querySelector("textarea") as HTMLTextAreaElement, "Use the cached cursor");
    act(() => root.render(createElement("div")));
    act(() => root.render(createElement(QuickSteerPopover, props)));
    expect((host.querySelector("textarea") as HTMLTextAreaElement).value).toBe("Use the cached cursor");
    stop();
  });

  it("locks Send with the hold note while held and keeps the draft", async () => {
    const { store, actions, stop } = await loadedStore("open");
    store.setDraft("m1", "Pause the migration");
    const { host } = render(createElement(QuickSteerPopover, { store, member, name: "Worker", onClose: vi.fn() }));
    act(() => (host.querySelector("[data-board-hold]") as HTMLButtonElement).click());
    expect(host.querySelector("[data-board-lock]")?.getAttribute("data-board-lock")).toBe("held");
    expect((host.querySelector("[data-board-send]") as HTMLButtonElement).disabled).toBe(true);
    keyDown(host.querySelector("textarea") as HTMLTextAreaElement, { key: "Enter", ctrlKey: true });
    expect(actions.filter((a) => a.action === "post")).toHaveLength(0);
    expect((host.querySelector("textarea") as HTMLTextAreaElement).value).toBe("Pause the migration");
    stop();
  });

  it("locks Send with the offline note when the connection is down", async () => {
    const { store, actions, stop } = await loadedStore("closed");
    store.setDraft("m1", "Retry later");
    const { host } = render(createElement(QuickSteerPopover, { store, member, name: "Worker", onClose: vi.fn() }));
    expect(host.querySelector("[data-board-lock]")?.getAttribute("data-board-lock")).toBe("offline");
    expect((host.querySelector("[data-board-send]") as HTMLButtonElement).disabled).toBe(true);
    expect(actions.filter((a) => a.action === "post")).toHaveLength(0);
    stop();
  });

  it("sends on Ctrl+Enter but not on the Enter that ends an IME composition", async () => {
    const { store, actions, stop } = await loadedStore("open");
    store.setDraft("m1", "\uD55C\uAE00 \uC548\uB0B4");
    const { host } = render(createElement(QuickSteerPopover, { store, member, name: "Worker", onClose: vi.fn() }));
    const textarea = host.querySelector("textarea") as HTMLTextAreaElement;
    keyDown(textarea, { key: "Enter", ctrlKey: true, isComposing: true });
    keyDown(textarea, { key: "Enter", ctrlKey: true, keyCode: 229 });
    expect(actions.filter((a) => a.action === "post")).toHaveLength(0);
    keyDown(textarea, { key: "Enter", ctrlKey: true });
    await act(async () => { for (let i = 0; i < 5; i += 1) await Promise.resolve(); });
    const posts = actions.filter((a) => a.action === "post");
    expect(posts).toHaveLength(1);
    expect(posts[0]?.input).toMatchObject({ boardId, kind: "instruction", to: ["m1"], broadcast: false, text: "\uD55C\uAE00 \uC548\uB0B4" });
    stop();
  });

  it("closes on Escape without letting it reach the board, but not during composition", async () => {
    const { store, stop } = await loadedStore("open");
    const onClose = vi.fn();
    const boardEscape = vi.fn();
    const { host } = render(createElement("div", { onKeyDown: boardEscape }, createElement(QuickSteerPopover, { store, member, name: "Worker", onClose })));
    const textarea = host.querySelector("textarea") as HTMLTextAreaElement;
    keyDown(textarea, { key: "Escape", isComposing: true });
    expect(onClose).not.toHaveBeenCalled();
    keyDown(textarea, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(boardEscape).toHaveBeenCalledTimes(1);
    stop();
  });
});

describe("AttentionStrip hold note", () => {
  it("shows one line while held and Resume releases it", async () => {
    const { store, stop } = await loadedStore("open");
    const onResume = vi.fn();
    const props = { items: [], store, nameOf: () => "", presenceOf: () => "unknown" as const, onJump: vi.fn(), onSteer: vi.fn(), onResume, canResolve: true, resolve: { pending: new Set<string>(), error: null }, onResolve: vi.fn() };
    const { host, root } = render(createElement(AttentionStrip, { ...props, held: true }));
    expect(host.querySelector("[data-board-held-note]")?.textContent).toContain("Sending is on hold. Your draft is saved.");
    act(() => (host.querySelector("[data-board-held-note] button") as HTMLButtonElement).click());
    expect(onResume).toHaveBeenCalledTimes(1);
    act(() => root.render(createElement(AttentionStrip, { ...props, held: false })));
    expect(host.querySelector("[data-board-held-note]")).toBeNull();
    expect(host.querySelector("[data-board-calm]")).not.toBeNull();
    stop();
  });

  it("offers Resolve on every item, Quick steer only to members still on the board, and Clear all for stale items", async () => {
    const { store, stop } = await loadedStore("open");
    const item = (seq: number, memberId: string, stale: boolean) => ({
      rootEventId: "e" + seq, reason: "blocked" as const, count: 1, eventIds: ["e" + seq], staleEventIds: stale ? ["e" + seq] : [], stale, held: false,
      event: { boardId, epoch: "ep", seq, eventId: "e" + seq, author: { kind: "member" as const, memberId }, kind: "blocked" as const, text: "need a key", to: [], rootEventId: "e" + seq, hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], provenance: { kind: "trusted" as const }, createdAt: "2026-01-01T00:00:00Z" },
    });
    const onResolve = vi.fn();
    const live = item(3, "live", false), gone = item(2, "gone", true);
    const { host } = render(createElement(AttentionStrip, {
      items: [live, gone], held: false, store, nameOf: (author: { kind: string; memberId?: string }) => author.memberId === "gone" ? "Release lane" : "Docs lane",
      presenceOf: (author: { kind: string; memberId?: string }) => (author.memberId === "gone" ? "departed" : "active"),
      onJump: vi.fn(), onSteer: vi.fn(), onResume: vi.fn(), canResolve: true, resolve: { pending: new Set<string>(), error: null }, onResolve,
    }));
    expect(host.querySelector("[data-board-steer-open=live]")).not.toBeNull();
    expect(host.querySelector(".board-section__pill")?.textContent).toBe("1");
    act(() => (host.querySelector("[data-board-attention-stale-toggle]") as HTMLButtonElement).click());
    expect(host.querySelector("[data-board-steer-open=gone]")).toBeNull();
    expect(host.querySelector("[data-board-attention-stale=departed]")?.textContent).toBe("Left the board");
    expect(host.textContent).toContain("Release lane");
    act(() => (host.querySelector("[data-board-resolve=e3]") as HTMLButtonElement).click());
    expect(onResolve).toHaveBeenLastCalledWith([live], "all");
    act(() => (host.querySelector("[data-board-clear-stale]") as HTMLButtonElement).click());
    expect(onResolve).toHaveBeenLastCalledWith([gone], "stale");
    stop();
  });
});

describe("BoardSeqLink", () => {
  it("shows a compacted seq as unavailable without reading it", async () => {
    const { store, actions, stop } = await loadedStore("open");
    const reads = actions.filter((a) => a.action === "read").length;
    const { host } = render(createElement(BoardSeqLink, { seq: 1, store, onJump: vi.fn() }));
    const button = host.querySelector("button") as HTMLButtonElement;
    await act(async () => { button.focus(); await Promise.resolve(); });
    expect(host.querySelector("[role=tooltip]")?.textContent).toBe("This update is unavailable.");
    expect(button.getAttribute("data-unavailable")).toBe("true");
    expect(actions.filter((a) => a.action === "read").length).toBe(reads);
    stop();
  });

  it("reads one uncached seq exactly and shows it unavailable when that seq does not come back", async () => {
    const { store, actions, stop } = await loadedStore("open");
    const { host } = render(createElement(BoardSeqLink, { seq: 3, store, onJump: vi.fn() }));
    await act(async () => { (host.querySelector("button") as HTMLButtonElement).focus(); for (let i = 0; i < 5; i += 1) await Promise.resolve(); });
    expect(actions.at(-1)).toMatchObject({ action: "read", input: { boardId, afterSeq: 2, epoch: "ep", limit: 1 } });
    expect(host.querySelector("[role=tooltip]")?.textContent).toBe("This update is unavailable.");
    stop();
  });
});


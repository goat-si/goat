// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { BoardEvent, BoardMembership } from "@goat2/contracts-rs";
import type { BoardSource } from "../features/board/boardSource.ts";
import { BoardStore } from "../features/board/boardState.ts";
import { BoardEventRow } from "./BoardEventRow.tsx";
import { QuickSteerPopover } from "./QuickSteerPopover.tsx";
import "../i18n/groups/board.ts";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const event: BoardEvent = { boardId: "brd_a", epoch: "ep", seq: 1, eventId: "e1", author: { kind: "person" }, kind: "progress", text: "<img src=x onerror=alert(1)>", to: [], rootEventId: "e1", hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], provenance: { kind: "untrusted_data", source: "external" }, createdAt: "2026-01-01T00:00:00Z" };
const member: BoardMembership = { memberId: "m", threadKey: "t", origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 0, trustPartition: "personal" };
const source = { subscribeBoard: () => ({ answer: Promise.resolve({ ok: true, value: { boardSubscription: { boardId: "brd_a", afterSeq: 0 } } }), close: () => {} }), boardAction: vi.fn() } as unknown as BoardSource;
let unmount: (() => void) | undefined;
afterEach(() => { unmount?.(); unmount = undefined; document.body.innerHTML = ""; });
function render(node: ReturnType<typeof createElement>) { const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(node)); unmount = () => act(() => root.unmount()); return { host, root }; }
it("renders external event content as literal text with a provenance badge", () => {
  const store = new BoardStore(source, "brd_a"); const { host } = render(createElement(BoardEventRow, { event, delivery: null, highlighted: false, store, onJump: vi.fn() }));
  expect(host.textContent).toContain(event.text); expect(host.querySelector("img")).toBeNull(); expect(host.querySelector("[data-board-external]")?.textContent).toContain("external");
});
it("keeps a quick steer draft across unmount and remount", () => {
  const store = new BoardStore(source, "brd_a"); store.setDraft("m", "keep this"); const props = { machine: null, store, member, name: "Member", onClose: vi.fn() };
  const { host, root } = render(createElement(QuickSteerPopover, props)); expect(host.querySelector("textarea")?.value).toBe("keep this");
  act(() => root.render(null)); act(() => root.render(createElement(QuickSteerPopover, props))); expect(host.querySelector("textarea")?.value).toBe("keep this");
  expect(host.querySelector<HTMLButtonElement>("[data-board-send]")?.disabled).toBe(true);
});

it("shows loaded sequence previews as text and jumps on click", async () => {
  const boardId = "brd_a";
  const summary = { boardId, ownerThreadId: "a", epoch: "ep", highWater: 1, retainedFromSeq: 1, activeMemberCount: 1, planRevision: 0, tombstoned: false, readOnly: false };
  const src = { subscribeBoard: () => ({ answer: Promise.resolve({ ok: true, value: { boardSubscription: { boardId, summary, afterSeq: 0 } } }), close: () => {} }), boardAction: async (a: { action: string }) => ({ ok: true, value: { boardAction: { action: a.action, result: a.action === "read" ? { boardId, epoch: "ep", events: [event], highWater: 1, retainedFromSeq: 1, nextAfterSeq: 1, more: false } : a.action === "members" ? { boardId, members: [] } : { plan: { boardId, revision: 0, outcomes: [] } } } } }) } as unknown as BoardSource;
  const store = new BoardStore(src, boardId, { releaseGraceMs: 0 }); const stop = store.subscribe(() => {}); await act(async () => { for (let i = 0; i < 15; i++) await Promise.resolve(); });
  const { BoardSeqLink } = await import("./BoardSeqLink.tsx"); const jump = vi.fn(); const { host } = render(createElement(BoardSeqLink, { seq: 1, store, onJump: jump }));
  const button = host.querySelector("button")!; act(() => button.focus()); expect(host.querySelector('[role="tooltip"]')?.textContent).toBe(event.text); expect(host.querySelector("img")).toBeNull();
  act(() => button.click()); expect(jump).toHaveBeenCalledWith(1); stop();
});

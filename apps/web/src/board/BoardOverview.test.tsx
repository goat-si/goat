// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { BoardUpdate } from "@goat2/contracts-rs";
import { BoardOverview } from "./BoardOverview.tsx";
import type { BoardHostClient } from "../features/board/boardClient.ts";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const boardId = "brd_owner", epoch = "ep";
const member = { memberId: "m", threadKey: "child", origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 0, trustPartition: "personal" };
function fake(empty = false) {
  let update: (u: BoardUpdate) => void = () => {};
  const summary = { boardId, ownerThreadId: "owner", epoch, highWater: 3, retainedFromSeq: 1, activeMemberCount: 1, planRevision: 1, tombstoned: false, readOnly: false };
  const makeEvent = (seq: number) => ({ boardId, epoch, seq, eventId: `e${seq}`, author: { kind: "member", memberId: "m" }, kind: seq === 1 ? "ask" : "progress", text: `message ${seq}`, to: [], rootEventId: `e${seq}`, hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], provenance: { kind: "trusted" }, createdAt: "2026-01-01T00:00:00Z" });
  const client = { subscribe: () => () => {}, getSnapshot: () => ({ connection: "open", state: { cards: {} } }), subscribeBoard: (_: string, cb: (u: BoardUpdate) => void) => { update = cb; return { answer: Promise.resolve({ ok: true, value: { boardSubscription: { boardId, summary, afterSeq: 0 } } }), close: () => {} }; }, boardAction: async (a: { action: string }) => ({ ok: true, value: { boardAction: { action: a.action, result: a.action === "read" ? { boardId, epoch, events: [makeEvent(1), makeEvent(2)], highWater: 3, retainedFromSeq: 1, nextAfterSeq: 2, more: false } : a.action === "members" ? { boardId, members: [member] } : { plan: { boardId, revision: 1, ...(empty ? {} : { goal: { title: "Ship the goal", line: "Done" } }), outcomes: empty ? [] : Array.from({ length: 8 }, (_, i) => ({ id: `o${i}`, text: `Outcome ${i}` })) } } } } }), command: vi.fn(), changeOrchestration: vi.fn() } as unknown as BoardHostClient;
  return { client, push: (u: BoardUpdate) => update(u), makeEvent };
}
let dispose: (() => void) | undefined;
afterEach(() => { dispose?.(); dispose = undefined; localStorage.clear(); document.body.innerHTML = ""; });
async function renderBoard(empty = false) {
  const f = fake(empty); const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); const close = vi.fn();
  await act(async () => { root.render(createElement(BoardOverview, { client: f.client, threadId: "owner", onClose: close, onOpenThread: vi.fn() })); for (let i = 0; i < 30; i++) await Promise.resolve(); });
  dispose = () => act(() => root.unmount()); return { ...f, host, close };
}
it("shows goal, attention, timeline and expands outcomes", async () => {
  const { host } = await renderBoard(); expect(host.textContent).toContain("Ship the goal"); expect(host.querySelector("[data-board-attention] [data-board-attention-item]")).not.toBeNull(); expect(host.querySelector("[data-board-timeline]")?.textContent).toContain("message 1");
  expect(host.querySelectorAll("[data-board-outcomes] li")).toHaveLength(6); act(() => host.querySelector<HTMLButtonElement>("[data-board-show-all]")!.click()); expect(host.querySelectorAll("[data-board-outcomes] li")).toHaveLength(8);
});
it("opens the editor for an empty plan", async () => {
  const { host } = await renderBoard(true); expect(host.querySelector("[data-board-empty-plan]")).not.toBeNull(); act(() => host.querySelector<HTMLButtonElement>("[data-board-create-plan]")!.click()); expect(host.querySelector("[data-board-plan-editor]")).not.toBeNull();
});
it("one click on an empty board's Add outcome gives a focused outcome field (P2-I18N)", async () => {
  const { host } = await renderBoard(true);
  act(() => host.querySelector<HTMLButtonElement>("[data-board-create-plan]")!.click());
  const fields = host.querySelectorAll<HTMLInputElement>("[data-board-outcome-input]");
  expect(fields).toHaveLength(1);
  expect(fields[0]!.value).toBe("");
  await act(async () => { await new Promise((resolve) => requestAnimationFrame(() => resolve(null))); });
  expect(document.activeElement).toBe(fields[0]);
});
it("closes the steer popover before the board and ignores IME Escape", async () => {
  const { host, close } = await renderBoard(); act(() => host.querySelector<HTMLButtonElement>('[data-board-steer-open="m"]')!.click());
  const textarea = host.querySelector("textarea")!; act(() => textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, isComposing: true, keyCode: 229 }))); expect(host.querySelector("[data-board-steer]")).not.toBeNull(); expect(close).not.toHaveBeenCalled();
  act(() => textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))); expect(host.querySelector("[data-board-steer]")).toBeNull(); expect(close).not.toHaveBeenCalled();
  act(() => host.querySelector("[data-board-overview]")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))); expect(close).toHaveBeenCalledTimes(1);
});
it("keeps the new divider fixed after markSeen and later events", async () => {
  localStorage.setItem("goat2.board.seen.brd_owner", "1"); const { host, client, push, makeEvent } = await renderBoard();
  const { boardStoreOfThread } = await import("../features/board/useBoard.ts"); const store = boardStoreOfThread(client, "owner")!;
  expect(host.querySelector("[data-board-new-divider]")?.closest("[data-board-group]")?.getAttribute("data-board-group")).toBe("2");
  act(() => { store.markSeen(); push({ type: "event", event: makeEvent(3) as never }); });
  expect(host.querySelector("[data-board-new-divider]")?.closest("[data-board-group]")?.getAttribute("data-board-group")).toBe("2");
});
it("shows a held note and Resume clears it", async () => {
  const { host, client } = await renderBoard(); const { boardStoreOfThread } = await import("../features/board/useBoard.ts"); const store = boardStoreOfThread(client, "owner")!;
  act(() => store.setHeld(true)); const note = host.querySelector("[data-board-held-note]"); expect(note).not.toBeNull();
  act(() => note!.querySelector("button")!.click()); expect(store.getSnapshot().held).toBe(false); expect(host.querySelector("[data-board-held-note]")).toBeNull();
});
it("locks quick steer on hold, preserves its draft, and guards composing Enter", async () => {
  const { host, client } = await renderBoard(); const { boardStoreOfThread } = await import("../features/board/useBoard.ts"); const store = boardStoreOfThread(client, "owner")!;
  act(() => { store.setDraft("m", "A draft"); host.querySelector<HTMLButtonElement>('[data-board-steer-open="m"]')!.click(); });
  expect(host.querySelector("textarea")?.value).toBe("A draft");
  act(() => store.setHeld(true)); expect(host.querySelector('[data-board-lock="held"]')).not.toBeNull(); expect(host.querySelector<HTMLButtonElement>("[data-board-send]")?.disabled).toBe(true);
  act(() => store.setHeld(false)); const send = vi.spyOn(store, "sendSteer").mockResolvedValue(false); const textarea = host.querySelector("textarea")!;
  act(() => textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", metaKey: true, isComposing: true, keyCode: 229, bubbles: true }))); expect(send).not.toHaveBeenCalled();
  act(() => textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true }))); expect(send).toHaveBeenCalledTimes(1);
  act(() => host.querySelector<HTMLButtonElement>('[data-board-steer-open="m"]')!.click()); act(() => host.querySelector<HTMLButtonElement>('[data-board-steer-open="m"]')!.click()); expect(host.querySelector("textarea")?.value).toBe("A draft"); send.mockRestore();
});
it("does not render the entry until ready and then shows the attention count", async () => {
  const { BoardEntry } = await import("./BoardEntry.tsx"); const f = fake(); const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  act(() => root.render(createElement(BoardEntry, { client: f.client, threadId: "owner", open: false, onToggle: vi.fn() })));
  expect(host.querySelector("[data-board-entry]")).toBeNull();
  await act(async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); });
  expect(host.querySelector("[data-board-entry]")).not.toBeNull(); expect(host.querySelector("[data-board-entry-count]")?.textContent).toBe("1");
  act(() => root.unmount()); host.remove();
});

it("can reload the competing plan after a resync read fails without losing the draft", async () => {
  const { client, host, push } = await renderBoard();
  const { boardStoreOfThread } = await import("../features/board/useBoard.ts");
  const store = boardStoreOfThread(client, "owner")!;
  const action = client.boardAction;
  let failRead = false;
  vi.spyOn(client, "boardAction").mockImplementation(async (input) => {
    if (input.action === "plan_update") {
      return { type: "command_result", reqId: "u", ok: false, error: { code: "unavailable", reason: "plan_conflict", message: "", retryable: false } };
    }
    if (input.action === "plan_read" && failRead) throw new Error("offline");
    return action(input);
  });
  await act(async () => {
    store.beginPlanEdit();
    store.updatePlanDraft((draft) => ({ ...draft, goal: { title: "Keep this draft", line: "" } }));
    await store.savePlan();
  });
  expect(host.querySelector("[data-board-plan-conflict]")).not.toBeNull();
  failRead = true;
  await act(async () => { push({ type: "resync", boardId, error: { code: "cursor_expired", message: "" } }); });
  expect(store.getSnapshot().view.plan).toBeNull();
  const retry = host.querySelector<HTMLButtonElement>("[data-board-retry-plan]");
  expect(retry).not.toBeNull();
  failRead = false;
  await act(async () => { retry!.click(); });
  expect(host.querySelector("[data-board-plan-conflict]")?.textContent).toContain("Ship the goal");
  expect(store.getSnapshot().plan.draft?.goal.title).toBe("Keep this draft");
  expect(host.querySelector<HTMLButtonElement>("[data-board-plan-save]")?.disabled).toBe(true);
});

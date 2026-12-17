// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { BoardUpdate } from "@goat2/contracts-rs";
import { BoardOverview } from "./BoardOverview.tsx";
import type { BoardHostClient } from "../features/board/boardClient.ts";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const boardId = "brd_owner", epoch = "ep";
const member = { memberId: "m", threadKey: "child", origin: "explicit_join" as const, membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 0, trustPartition: "personal" as const };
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
  const f = fake(empty); const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const render = (visible: boolean) => root.render(createElement(BoardOverview, { client: f.client, threadId: "owner", visible, onOpenThread: vi.fn() }));
  await act(async () => { render(true); for (let i = 0; i < 30; i++) await Promise.resolve(); });
  // The right panel keeps the Board pane mounted while it closes (its close animation) with visible false.
  const setVisible = (visible: boolean) => act(() => render(visible));
  dispose = () => act(() => root.unmount()); return { ...f, host, setVisible };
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
it("closes the steer popover on Escape, ignores IME Escape, and keeps the docked board", async () => {
  const { host } = await renderBoard(); act(() => host.querySelector<HTMLButtonElement>('[data-board-steer-open="m"]')!.click());
  const textarea = host.querySelector("textarea")!; act(() => textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, isComposing: true, keyCode: 229 }))); expect(host.querySelector("[data-board-steer]")).not.toBeNull();
  act(() => textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))); expect(host.querySelector("[data-board-steer]")).toBeNull();
  const escape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  act(() => host.querySelector("[data-board-overview]")!.dispatchEvent(escape));
  // With no popover open, Escape is left to the page (the board is a panel tab; its tab and the panel toggle close it).
  expect(escape.defaultPrevented).toBe(false); expect(host.querySelector("[data-board-overview]")).not.toBeNull();
});
it("marks the board seen and releases held attention in the commit that hides it, and re-pins the divider when shown", async () => {
  localStorage.setItem("goat2.board.seen.brd_owner", "1"); const { host, client, push, makeEvent, setVisible } = await renderBoard();
  const { boardStoreOfThread } = await import("../features/board/useBoard.ts"); const store = boardStoreOfThread(client, "owner")!;
  const seen = vi.spyOn(store, "markSeen"); const release = vi.spyOn(store, "releaseAttentionHolds");
  push({ type: "event", event: makeEvent(3) as never });
  expect(seen).not.toHaveBeenCalled();
  setVisible(false);
  // Still mounted (closing), already marked: an event arriving now is not marked seen by a later unmount.
  expect(host.querySelector("[data-board-overview]")).not.toBeNull(); expect(seen).toHaveBeenCalledTimes(1); expect(release).toHaveBeenCalledTimes(1);
  expect(localStorage.getItem("goat2.board.seen.brd_owner")).toBe("3");
  setVisible(false); expect(seen).toHaveBeenCalledTimes(1);
  setVisible(true);
  expect(host.querySelector("[data-board-new-divider]")).toBeNull();
  dispose?.(); dispose = undefined; expect(seen).toHaveBeenCalledTimes(2); expect(release).toHaveBeenCalledTimes(2);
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
it("shows the needs-you count only once something needs the person, with its label and the chip that opens the board", async () => {
  const { BoardTabCount } = await import("./BoardTabCount.tsx"); const f = fake(); const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const onOpen = vi.fn();
  act(() => root.render(createElement("div", null,
    createElement(BoardTabCount, { client: f.client, threadId: "owner", placement: "tab", id: "tab-count" }),
    createElement(BoardTabCount, { client: f.client, threadId: "owner", placement: "chip", onOpen }))));
  expect(host.querySelector("[data-board-count]")).toBeNull();
  await act(async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); });
  const tab = host.querySelector('[data-board-count-placement="tab"]')!;
  expect(tab.id).toBe("tab-count"); expect(tab.getAttribute("data-board-count")).toBe("1"); expect(tab.textContent).toBe("1Needs you 1");
  const chip = host.querySelector<HTMLButtonElement>('[data-board-count-placement="chip"]')!;
  expect(chip.getAttribute("aria-label")).toBe("Open board, Needs you 1"); act(() => chip.click()); expect(onOpen).toHaveBeenCalledTimes(1);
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

it("filters the timeline and restores All before an outcome jumps across channels", async () => {
  const { host, push, makeEvent } = await renderBoard();
  act(() => {
    push({ type: "channels", boardId, revision: 1, channels: [{ name: "bugs", subscribers: ["m"], archived: false, createdAt: "2026-01-01" }] });
    push({ type: "member", membership: { ...member, alias: "qa", hostName: "linux", muted: true, channels: ["bugs"] } });
    push({ type: "plan", plan: { boardId, revision: 2, outcomes: [{ id: "o", text: "Fix", channel: "bugs", members: ["@qa"] }] } });
    push({ type: "event", event: { ...makeEvent(3), channel: "bugs", to: ["m"] } as Extract<BoardUpdate, { type: "event" }>["event"] });
  });
  const click = (selector: string) => act(() => host.querySelector<HTMLButtonElement>(selector)!.click());
  expect(host.querySelector("[data-board-members]")?.textContent).toContain("@qa");
  expect(host.querySelector('[data-board-status-label="muted"]')).not.toBeNull();
  expect(host.querySelector('[data-board-outcome-status="working"]')?.textContent).toContain("@linux");
  click('[data-board-channel="main"]');
  expect(host.querySelector('[data-board-seq="3"]')).toBeNull();
  click('[data-board-outcome] [data-board-seq-link="3"]');
  expect(host.querySelector('[data-board-channel="all"]')?.getAttribute("aria-selected")).toBe("true");
  const target = host.querySelector<HTMLElement>('[data-board-seq="3"][data-highlighted]')!;
  expect(target.textContent).toContain("→ @qa");
  target.scrollIntoView = vi.fn();
  await act(async () => { await new Promise(resolve => requestAnimationFrame(resolve)); });
  expect(target.scrollIntoView).toHaveBeenCalledWith({ block: "center" });
});

it.each([
  ["not_available", "The board’s machine is unavailable."],
  ["remote_outdated", "Update GOAT on the other machine"],
] as const)("shows a localized, retryable board refusal for %s", async (reason, copy) => {
  const { client } = fake();
  const host = document.createElement("div");
  const root = createRoot(host);
  dispose = () => act(() => root.unmount());
  const machine = { nodeId: "studio", name: "Studio" };
  const subscribeBoard: BoardHostClient["subscribeBoard"] = () => ({
    answer: Promise.resolve({ type: "command_result", reqId: "sub", ok: false,
      error: { code: "unavailable", reason, message: "raw error", retryable: false } }),
    close: vi.fn(),
  });
  await act(async () => root.render(<BoardOverview client={{ ...client, subscribeBoard }} machine={machine}
    threadId="owner" visible onOpenThread={vi.fn()} />));
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(copy);
  expect(host.querySelector('[role="alert"] button')).toBeTruthy();
  expect(host.querySelector('[aria-busy="true"]')).toBeNull();
});

it("uses only the owning machine's member card, navigation key and read position", async () => {
  const { threadKey } = await import("../host/threadIdentity.ts");
  const machine = { nodeId: "studio", name: "Studio" };
  const key = threadKey("child", machine);
  const cards = {
    child: { id: "child", title: "Local twin" },
    [key]: { id: "child", title: "Studio child", machine },
  } as unknown as Record<string, import("@goat2/contracts-rs").ThreadCard>;
  const client = { ...fake().client, getSnapshot: () => ({ state: { cards } }) };
  const host = document.createElement("div");
  const root = createRoot(host);
  const open = vi.fn();
  dispose = () => act(() => root.unmount());
  await act(async () => root.render(<BoardOverview client={client} machine={machine} threadId="owner" visible onOpenThread={open} />));
  expect(host.textContent).toContain("Studio child");
  expect(host.textContent).not.toContain("Local twin");
  act(() => host.querySelector<HTMLButtonElement>("[data-board-rescue]")!.click());
  act(() => host.querySelector<HTMLButtonElement>('[role="menuitem"]')!.click());
  expect(open).toHaveBeenCalledWith(key);
  dispose();
  dispose = undefined;
  expect(localStorage.getItem("goat2.board.seen.brd_owner")).toBeNull();
});

// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { BoardMembership, BoardSummary } from "@goat2/contracts-rs";
import type { BoardSource } from "../features/board/boardSource.ts";
import { BoardStore } from "../features/board/boardState.ts";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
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

function keyDown(target: Element, init: KeyboardEventInit & { keyCode?: number }) {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  if (init.keyCode !== undefined) Object.defineProperty(event, "keyCode", { value: init.keyCode });
  act(() => { target.dispatchEvent(event); });
}

describe("QuickSteerPopover", () => {
  it("locks Send with the offline note when the connection is down", async () => {
    const { store, actions, stop } = await loadedStore("closed");
    store.setDraft("m1", "Retry later");
    const { host } = render(createElement(QuickSteerPopover, { store, machine: null, member, name: "Worker", onClose: vi.fn() }));
    expect(host.querySelector("[data-board-lock]")?.getAttribute("data-board-lock")).toBe("offline");
    expect((host.querySelector("[data-board-send]") as HTMLButtonElement).disabled).toBe(true);
    expect(actions.filter((a) => a.action === "post")).toHaveLength(0);
    stop();
  });

  it("sends on Ctrl+Enter but not on the Enter that ends an IME composition", async () => {
    const { store, actions, stop } = await loadedStore("open");
    store.setDraft("m1", "\uD55C\uAE00 \uC548\uB0B4");
    const { host } = render(createElement(QuickSteerPopover, { store, machine: null, member, name: "Worker", onClose: vi.fn() }));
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

  it("asks about a key before it is posted", async () => {
    const { store, actions, stop } = await loadedStore("open");
    store.setDraft("m1", "use ghp_abcdefghij1234567890klmnop");
    // The member runs on Studio, although its board is here. Its agent reads the Vault of Studio.
    let cards: Record<string, unknown> = { [threadKey("t-worker", { nodeId: "studio" })]: { id: "t-worker", machine: { nodeId: "studio", name: "Studio" } } };
    const listeners = new Set<() => void>();
    const client = { getSnapshot: () => ({ connection: "open", state: { cards } }), subscribe: (listener: () => void) => (listeners.add(listener), () => listeners.delete(listener)), setDocumentHidden: () => {}, watchHostStatus: () => () => {}, watchHostCapability: (_field: string, receive: (on: boolean) => void) => (receive(true), () => {}) } as unknown as HostClient;
    const steer = createElement(QuickSteerPopover, { store, machine: null, member: { ...member, hostName: "studio.local" }, name: "Worker", onClose: vi.fn() });
    const { host } = render(createElement(HostProvider, { value: { client, now: () => new Date(0), desktop: false, build: null }, offline: null, children: steer }));
    const save = () => host.querySelector<HTMLButtonElement>('[data-shield-action="save"]')!;
    const click = (selector: string) => act(async () => { host.querySelector<HTMLButtonElement>(selector)!.click(); await vi.dynamicImportSettled(); });
    const posts = () => actions.filter((a) => a.action === "post").map((a) => (a.input as { text?: string }).text);
    await click("[data-board-send]");
    expect(posts()).toEqual([]);
    expect(host.querySelector("form [data-composer-secret-shield]")).toBeNull();
    expect([save().textContent?.includes("Studio"), save().disabled, host.querySelector('[data-shield-action="hold"]')]).toEqual([true, false, null]);
    // Without its card nobody knows where it runs, so nothing is saved or held.
    // The same with a second card of that thread, which a move can leave behind.
    for (const next of [{ ...cards, "t-worker": { id: "t-worker" } }, {}]) {
      act(() => { cards = next; for (const listener of listeners) listener(); });
      expect([save().disabled, host.textContent?.includes("studio.local"), host.querySelector('[data-shield-action="hold"]')]).toEqual([true, true, null]);
    }
    await click('[data-shield-action="redact"]');
    expect(posts()).toEqual(["use [REDACTED:github-token]"]);
    stop();
  });

  it("closes on Escape without letting it reach the board, but not during composition", async () => {
    const { store, stop } = await loadedStore("open");
    const onClose = vi.fn();
    const boardEscape = vi.fn();
    const { host } = render(createElement("div", { onKeyDown: boardEscape }, createElement(QuickSteerPopover, { store, machine: null, member, name: "Worker", onClose })));
    const textarea = host.querySelector("textarea") as HTMLTextAreaElement;
    keyDown(textarea, { key: "Escape", isComposing: true });
    expect(onClose).not.toHaveBeenCalled();
    keyDown(textarea, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(boardEscape).toHaveBeenCalledTimes(1);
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

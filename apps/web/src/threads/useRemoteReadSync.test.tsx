// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CommandBody, CommandResult, ThreadCard } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const sent: CommandBody[] = [];
let answers: Array<(r: CommandResult) => void> = [];
let support: boolean | null = true;
let hostCards: Record<string, ThreadCard> = {};
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
const fakeClient = {
  getSnapshot: () => ({ state: { cards: hostCards } }),
  subscribe: (callback: () => void) => { listeners.add(callback); return () => listeners.delete(callback); },
  command: (body: CommandBody) => {
    sent.push(body);
    return new Promise<CommandResult>((resolve) => answers.push(resolve));
  },
  remoteMarkRead: () => support,
};
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => fakeClient }));
vi.mock("@v1/surfaces", () => ({ remoteReadToast: vi.fn() }));

const { useRemoteReadSync } = await import("./useRemoteReadSync.ts");
const surfaces = await import("@v1/surfaces");
const { HOST_WITHOUT_REMOTE_READS_NOTICE } = await import("./remoteReadSync.ts");

const card = (id: string) => ({ id, machine: { nodeId: "air", name: "macbookair" }, appliedSeq: 3, unread: true }) as unknown as ThreadCard;

afterEach(() => {
  sent.length = 0;
  answers = [];
  support = true;
  document.body.innerHTML = "";
});

describe("useRemoteReadSync", () => {
  it("sends every pending remote read through the cap, from the app shell, as earlier sends finish", async () => {
    const cards = Object.fromEntries(Array.from({ length: 6 }, (_, i) => ["k" + i, card("t" + i)]));
    const positions = Object.fromEntries(Object.keys(cards).map((k) => [k, { seq: 3, excerpt: "" }]));
    hostCards = cards;
    function Shell() {
      useRemoteReadSync(positions);
      return null;
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    await act(async () => root.render(createElement(Shell)));
    expect(sent).toHaveLength(4);
    // Each answer frees a slot; the hook starts the next pending read without any card or position change.
    for (let i = 0; i < 6; i += 1) {
      const answer = answers.shift();
      if (!answer) break;
      await act(async () => answer({ type: "command_result", reqId: "r", ok: true }));
    }
    expect(sent.map((b) => (b as { threadId: string }).threadId).sort()).toEqual(["t0", "t1", "t2", "t3", "t4", "t5"]);
    act(() => root.unmount());
  });
});

it("reacts to a new remote card without rendering the shell and unsubscribes on unmount", async () => {
  hostCards = {};
  const positions = { early: { seq: 2, excerpt: "" }, late: { seq: 2, excerpt: "" } };
  let renders = 0;
  function Shell() {
    renders++;
    useRemoteReadSync(positions);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(createElement(Shell)));
  expect(sent).toHaveLength(0);
  hostCards = { early: card("first-arrival") };
  act(notify);
  expect(sent).toEqual([expect.objectContaining({ type: "mark_read", threadId: "first-arrival" })]);
  expect(renders).toBe(1);
  act(() => root.unmount());
  expect(listeners.size).toBe(0);
  hostCards = { ...hostCards, late: card("after-unmount") };
  act(notify);
  await act(async () => answers.shift()?.({ type: "command_result", reqId: "r", ok: true }));
  expect(sent).toHaveLength(1);
});

describe("useRemoteReadSync and this device's own host", () => {
  it("sends nothing until its host says it forwards remote read marks, and tells the person once when it does not", async () => {
    const cards = { h0: card("h0"), h1: card("h1") };
    const positions = { h0: { seq: 3, excerpt: "" }, h1: { seq: 3, excerpt: "" } };
    hostCards = cards;
    function Shell({ tick }: { tick: number }) {
      useRemoteReadSync(tick > 1 ? { ...positions } : positions);
      return null;
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const toast = vi.mocked(surfaces.remoteReadToast);
    toast.mockClear();
    // No host status yet: nothing goes out, nothing is said.
    support = null;
    await act(async () => root.render(createElement(Shell, { tick: 0 })));
    expect(sent).toEqual([]);
    expect(toast).not.toHaveBeenCalled();
    // An older host (it would ignore the machine and mark a same-id local thread): nothing goes out, one note.
    support = false;
    act(notify);
    await act(async () => root.render(createElement(Shell, { tick: 1 })));
    await act(async () => root.render(createElement(Shell, { tick: 2 })));
    expect(sent).toEqual([]);
    expect(toast.mock.calls).toEqual([[HOST_WITHOUT_REMOTE_READS_NOTICE]]);
    // The host is updated: the kept reads go to their machine.
    support = true;
    await act(async () => root.render(createElement(Shell, { tick: 3 })));
    expect(sent.map((b) => (b as { threadId: string }).threadId).sort()).toEqual(["h0", "h1"]);
    act(() => root.unmount());
  });
});

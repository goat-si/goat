// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CommandBody, CommandResult } from "../host/wire.ts";

const state = vi.hoisted(() => ({ client: null as unknown }));
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => state.client }));
import { markThreadUnread, readByPerson, resetManualUnreadForTests, useAttendedRead } from "./useReadBaselines.ts";
import "./attendedReadWatch.ts";

const sent: CommandBody[] = [];
let seq = 5;
let answer: { ok: boolean } = { ok: true };
let attends = true;
let machine: { nodeId: string; name: string } | undefined;

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | null = null;
const render = async (node: React.ReactNode) => {
  root = createRoot(document.createElement("div"));
  await act(async () => { root?.render(node); });
  await vi.waitFor(() => expect(listeners).not.toHaveLength(0));
};
const leave = () => { act(() => root?.unmount()); root = null; };
function Open({ id }: { id: string }) { useAttendedRead(id); return null; }
/** jsdom's own events are never trusted, so the window's listener is called with one that is. */
let listeners: Array<(event: Event) => void> = [];
const input = async (trusted = true) => {
  for (const heard of new Set(listeners)) heard({ isTrusted: trusted } as Event);
  await import("./attendedReadWatch.ts");
};

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  listeners = [];
  const add = window.addEventListener.bind(window);
  vi.spyOn(window, "addEventListener").mockImplementation((type: string, heard: EventListenerOrEventListenerObject, options?: boolean | AddEventListenerOptions) => {
    if (type === "pointerdown") listeners.push(heard as (event: Event) => void); else add(type, heard, options);
  });
  sent.length = 0; seq = 5; answer = { ok: true }; attends = true; machine = undefined; resetManualUnreadForTests();
  state.client = {
    getSnapshot: () => ({ state: { cards: { t1: { id: "t1", appliedSeq: seq, machine } } } }),
    readAttended: () => attends,
    remoteMarkRead: () => true,
    command: async (body: CommandBody) => { sent.push(body); return answer as CommandResult; },
  };
});
afterEach(() => { leave(); vi.useRealTimers(); vi.restoreAllMocks(); });

it("reads the conversation on the first real input, also at a position the window already marked", async () => {
  await render(<Open id="t1" />);
  expect(sent).toEqual([]);
  await input(false);
  expect(sent).toEqual([]);
  await input();
  expect(sent).toEqual([{ type: "mark_read", threadId: "t1", seq: 5 }]);
  await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
  await input();
  expect(sent).toHaveLength(1);
});

it("sends at most one every three seconds and the newest position last", async () => {
  await render(<Open id="t1" />);
  await input();
  for (seq of [6, 7, 8]) await input();
  expect(sent).toHaveLength(1);
  await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
  expect(sent.map((b) => (b as { seq: number }).seq)).toEqual([5, 8]);
});

it("sends again after a failure, and a waiting one as far as the person saw before leaving", async () => {
  answer = { ok: false };
  await render(<Open id="t1" />);
  await input();
  await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
  answer = { ok: true };
  await input();
  expect(sent).toHaveLength(2);
  seq = 9;
  await input();
  leave();
  seq = 10;
  await vi.advanceTimersByTimeAsync(3000);
  expect((sent.at(-1) as { seq: number }).seq).toBe(9);
});

it("names the machine of a thread that lives elsewhere", async () => {
  machine = { nodeId: "n2", name: "Air" };
  await render(<Open id="t1" />);
  await input();
  expect(sent).toEqual([{ type: "mark_read", threadId: "t1", seq: 5, machine }]);
});

it("does nothing without focus, for a thread marked unread by hand, or for a host that cannot tell reads apart", async () => {
  await render(<Open id="t1" />);
  vi.mocked(document.hasFocus).mockReturnValue(false);
  await input();
  vi.mocked(document.hasFocus).mockReturnValue(true);
  markThreadUnread("t1");
  await input();
  resetManualUnreadForTests();
  attends = false;
  await input();
  expect(sent).toEqual([]);
});

it("reads again at the same position after a window marked it with nobody there", async () => {
  await render(<Open id="t1" />);
  await input();
  expect(sent).toHaveLength(1);
  expect(readByPerson(state.client as never, "t1")).toBe(false);
  await input();
  expect(sent).toHaveLength(1);
  await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
  expect(sent.map((b) => (b as { seq: number }).seq)).toEqual([5, 5]);
});

it("reads only what was there at the input, not what arrives while its code loads", async () => {
  vi.resetModules();
  const fresh = await import("./useReadBaselines.ts");
  const Fresh = () => { fresh.useAttendedRead("t1"); return null; };
  await render(<Fresh />);
  for (const heard of new Set(listeners)) heard({ isTrusted: true } as Event);
  seq = 6;
  await vi.waitFor(() => expect(sent).toHaveLength(1));
  expect((sent[0] as { seq: number }).seq).toBe(5);
});

// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CommandBody, CommandResult } from "../host/wire.ts";

const state = vi.hoisted(() => ({ client: null as unknown, manual: false }));
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => state.client }));
vi.mock("./useReadBaselines.ts", () => ({ isThreadManuallyUnread: () => state.manual }));
import { useAttendedRead } from "./attendedRead.ts";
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
const input = (trusted = true) => { for (const heard of new Set(listeners)) heard({ isTrusted: trusted } as Event); };

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  listeners = [];
  const add = window.addEventListener.bind(window);
  vi.spyOn(window, "addEventListener").mockImplementation((type: string, heard: EventListenerOrEventListenerObject, options?: boolean | AddEventListenerOptions) => {
    if (type === "pointerdown") listeners.push(heard as (event: Event) => void); else add(type, heard, options);
  });
  sent.length = 0; seq = 5; answer = { ok: true }; attends = true; machine = undefined; state.manual = false;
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
  input(false);
  expect(sent).toEqual([]);
  input();
  expect(sent).toEqual([{ type: "mark_read", threadId: "t1", seq: 5 }]);
  await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
  input();
  expect(sent).toHaveLength(1);
});

it("sends at most one every three seconds and the newest position last", async () => {
  await render(<Open id="t1" />);
  input();
  for (seq of [6, 7, 8]) input();
  expect(sent).toHaveLength(1);
  await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
  expect(sent.map((b) => (b as { seq: number }).seq)).toEqual([5, 8]);
});

it("sends again after a failure, and a waiting one when the conversation is left", async () => {
  answer = { ok: false };
  await render(<Open id="t1" />);
  input();
  await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
  answer = { ok: true };
  input();
  expect(sent).toHaveLength(2);
  seq = 9;
  input();
  leave();
  expect((sent.at(-1) as { seq: number }).seq).toBe(9);
});

it("names the machine of a thread that lives elsewhere", async () => {
  machine = { nodeId: "n2", name: "Air" };
  await render(<Open id="t1" />);
  input();
  expect(sent).toEqual([{ type: "mark_read", threadId: "t1", seq: 5, machine }]);
});

it("does nothing without focus, for a thread marked unread by hand, or for a host that cannot tell reads apart", async () => {
  await render(<Open id="t1" />);
  vi.mocked(document.hasFocus).mockReturnValue(false);
  input();
  vi.mocked(document.hasFocus).mockReturnValue(true);
  state.manual = true;
  input();
  state.manual = false;
  attends = false;
  input();
  expect(sent).toEqual([]);
});

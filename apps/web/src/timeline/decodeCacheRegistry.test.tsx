// @vitest-environment jsdom
// Bot-Perf-UX-2: a remounted timeline reuses the items it decoded before (decodeCacheRegistry.ts), so switching back
// to a recently viewed bot or thread decodes nothing again; the registry keeps a bounded number of threads.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { line, item } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";

const capturedEntries: unknown[][] = [];
vi.mock("../components/chat/MessagesTimeline.tsx", () => ({
  MessagesTimeline: (props: { readonly timelineEntries: unknown[] }) => {
    capturedEntries.push(props.timelineEntries);
    return createElement("div", { "data-testid": "mock-timeline" });
  },
}));

import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";
import { CLOSED_THREADS_KEPT } from "@goat2/client";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import { MAX_CACHED_TIMELINES, timelineDecodeCache } from "./decodeCacheRegistry.ts";
import { projectGoat2Lines } from "./projectThread.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const T = "2026-12-11T01:00:00.000Z";
const at = (s: number) => new Date(Date.parse(T) + s * 1000).toISOString();
function conversation(threadId: string, turns: number): LogLine[] {
  const out: LogLine[] = [];
  for (let i = 0; i < turns; i++) {
    const s = i * 4;
    out.push(
      line(s + 1, at(s + 1), { type: "input.accepted", inputId: "i" + i, from: { kind: "user" }, mode: "followup", text: "ask " + i, clientRequestId: "c" + i } as unknown as Parameters<typeof line>[2]),
      line(s + 2, at(s + 2), { type: "run.started", runId: "r" + i, inputIds: ["i" + i], generation: 1, engineRef: null }),
      line(s + 3, at(s + 3), { type: "item.completed", runId: "r" + i, engineLocator: null, item: item(threadId, "r" + i, "a" + i, at(s + 3), { type: "assistant_message", messageId: "m" + i, text: "answer " + i, streaming: false }) }),
      line(s + 4, at(s + 4), { type: "run.finished", runId: "r" + i, outcome: "completed" }),
    );
  }
  return out;
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;
function mount(threadId: string, lines: LogLine[]) {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(createElement(V1ThreadTimeline, { threadId, lines, streaming: {}, running: false as unknown as NonNullable<import("react").ComponentProps<typeof V1ThreadTimeline>["running"]>, onOpenThread: () => {} }));
  });
}
function unmount() {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
}
// Timelines here render without a host client: they share the registry's client-less scope (each test uses its own ids).
const decoded = (threadId: string) => [...timelineDecodeCache(null, threadId).values()].map((entry) => entry.value);

afterEach(() => {
  if (root) unmount();
  capturedEntries.length = 0;
});

describe("timeline decode cache shared across remounts", () => {
  it("remounting a thread's timeline reuses every decoded item (0 decodes) and hands v1 the same items", () => {
    const lines = conversation("bot-a", 30);
    mount("bot-a", lines);
    const first = decoded("bot-a");
    expect(first.length).toBeGreaterThanOrEqual(60);
    const firstEntries = capturedEntries.at(-1)!;
    unmount();

    mount("bot-b", conversation("bot-b", 5));
    unmount();

    mount("bot-a", lines);
    const second = decoded("bot-a");
    expect(second).toHaveLength(first.length);
    // A decode makes a new object; the same object means the remount decoded nothing.
    second.forEach((value, i) => expect(value).toBe(first[i]));
    const secondEntries = capturedEntries.at(-1)!;
    expect(secondEntries).toHaveLength(firstEntries.length);
  });

  it("keeps at most MAX_CACHED_TIMELINES threads and evicts the least recently viewed one", () => {
    const a = conversation("t-0", 3);
    mount("t-0", a);
    const before = decoded("t-0");
    unmount();
    for (let i = 1; i <= MAX_CACHED_TIMELINES; i++) {
      mount("t-" + i, conversation("t-" + i, 2));
      unmount();
    }
    // The newest MAX_CACHED_TIMELINES threads are still held, with their items.
    for (let i = 1; i <= MAX_CACHED_TIMELINES; i++) expect(timelineDecodeCache(null, "t-" + i).size).toBeGreaterThan(0);
    // ...which made them the newest again and left t-0 evicted: it comes back empty and decodes once more.
    mount("t-0", a);
    const after = decoded("t-0");
    expect(after).toHaveLength(before.length);
    after.forEach((value, i) => expect(value).not.toBe(before[i]));
  });
});

describe("decodeCacheRegistry", () => {
  it("returns one cache per thread and client, refreshes recency on use, and bounds the count", () => {
    const client = {};
    const first = timelineDecodeCache(client, "x");
    expect(timelineDecodeCache(client, "x")).toBe(first);
    expect(timelineDecodeCache(null, "x")).not.toBe(first);
    for (let i = 0; i < MAX_CACHED_TIMELINES - 1; i++) timelineDecodeCache(client, "y" + i);
    // "x" is the oldest; using it again keeps it past the next insertion.
    timelineDecodeCache(client, "x");
    timelineDecodeCache(client, "z");
    const y0 = timelineDecodeCache(client, "y0");
    expect(y0.size).toBe(0);
    // Asking for y0 again (a new cache) pushed out y1, the least recently used; "x" is still held.
    expect(timelineDecodeCache(client, "x")).toBe(first);
  });

  it("holds as many threads as keep their lines, and drops them when the window hides or memory runs low", () => {
    expect(MAX_CACHED_TIMELINES).toBe(CLOSED_THREADS_KEPT);
    const client = {};
    for (const reason of ["window-hidden", "memory-watchdog"] as const) {
      const cache = timelineDecodeCache(client, "x");
      projectGoat2Lines("x", conversation("x", 2), undefined, cache);
      noteIdleReclaimCandidate("thread-switch");
      expect(timelineDecodeCache(client, "x")).toBe(cache);
      noteIdleReclaimCandidate(reason);
      expect(timelineDecodeCache(client, "x")).not.toBe(cache);
      // A mounted timeline still projects from the one it holds.
      expect(cache.size).toBeGreaterThan(0);
    }
  });

  it("a cleared thread empties its cache, so a reset never serves an old item", () => {
    const cache = timelineDecodeCache(null, "reset");
    const lines = conversation("reset", 4);
    const full = projectGoat2Lines("reset", lines, undefined, cache);
    expect(cache.size).toBe(full.visibleTurnItems.length);
    projectGoat2Lines("reset", [], undefined, cache);
    expect(cache.size).toBe(0);
    const again = projectGoat2Lines("reset", lines, undefined, cache);
    again.visibleTurnItems.forEach((value, i) => expect(value).not.toBe(full.visibleTurnItems[i]));
    expect(again.visibleTurnItems).toEqual(full.visibleTurnItems);
  });
});

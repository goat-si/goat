import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { readTimelinePosition, rememberTimelinePosition } from "../components/chat/timelineScrollAnchoring.ts";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import { OLDER_LINES_AWAY_MS, trackOlderLinesReader } from "./olderLinesReader.ts";

const settle = () => new Promise<void>((resolve) => queueMicrotask(resolve));
const position = (atEnd: boolean) => ({ rowId: "r", offsetWithinRow: 0, scrollOffset: 0, atEnd });
let key = 0;
let threadKey = "";
beforeEach(() => { threadKey = "env:t" + ++key; });

describe("the reader of a thread's older lines", () => {
  it("releases them when the reader leaves the thread at its live end", async () => {
    const client = { releaseOlderLines: vi.fn() };
    const leave = trackOlderLinesReader(client, "t", threadKey);
    rememberTimelinePosition(threadKey, position(true), true);
    leave();
    expect(client.releaseOlderLines).not.toHaveBeenCalled();
    await settle();
    expect(client.releaseOlderLines.mock.calls).toEqual([["t"]]);
  });

  it("keeps them for a reader who left inside the history, so the place is still there", async () => {
    const client = { releaseOlderLines: vi.fn() };
    const leave = trackOlderLinesReader(client, "t", threadKey);
    // The timeline writes its last position while it goes away, after this cleanup.
    leave();
    rememberTimelinePosition(threadKey, position(false), false);
    await settle();
    expect(client.releaseOlderLines).not.toHaveBeenCalled();
  });

  it("waits for the last of two timelines and for a remount", async () => {
    const client = { releaseOlderLines: vi.fn() };
    const first = trackOlderLinesReader(client, "t", threadKey);
    const second = trackOlderLinesReader(client, "t", threadKey);
    first();
    await settle();
    expect(client.releaseOlderLines).not.toHaveBeenCalled();
    second();
    const again = trackOlderLinesReader(client, "t", threadKey);
    await settle();
    expect(client.releaseOlderLines).not.toHaveBeenCalled();
    again();
    await settle();
    expect(client.releaseOlderLines).toHaveBeenCalledTimes(1);
  });
});

describe("history left behind by a scrolled-up reader", () => {
  type Answer = "released" | "loading" | "none";
  async function leaveScrolledUp(answer: () => Answer) {
    const client = { releaseOlderLines: vi.fn(answer) };
    const leave = trackOlderLinesReader(client, "t", threadKey);
    rememberTimelinePosition(threadKey, position(false), false);
    leave();
    await settle();
    expect(client.releaseOlderLines).not.toHaveBeenCalled();
    return client;
  }
  afterEach(() => { vi.restoreAllMocks(); });

  it("goes once the reader has been away for a while, and the thread then opens at its end", async () => {
    const start = Date.now();
    const client = await leaveScrolledUp(() => "released");
    noteIdleReclaimCandidate("thread-switch");
    noteIdleReclaimCandidate("window-hidden");
    expect(client.releaseOlderLines).not.toHaveBeenCalled();
    vi.spyOn(Date, "now").mockReturnValue(start + OLDER_LINES_AWAY_MS + 1_000);
    noteIdleReclaimCandidate("thread-switch");
    expect(client.releaseOlderLines.mock.calls).toEqual([["t"]]);
    expect(readTimelinePosition(threadKey)).toMatchObject({ rowId: "r", atEnd: true });
    noteIdleReclaimCandidate("memory-watchdog");
    expect(client.releaseOlderLines).toHaveBeenCalledTimes(1);
  });

  it("goes at once on the watchdog, waits for a page on its way, and keeps the place when nothing was loaded", async () => {
    let answer: Answer = "loading";
    const client = await leaveScrolledUp(() => answer);
    noteIdleReclaimCandidate("memory-watchdog");
    expect(readTimelinePosition(threadKey)?.atEnd).toBe(false);
    answer = "none";
    noteIdleReclaimCandidate("memory-watchdog");
    noteIdleReclaimCandidate("memory-watchdog");
    expect(client.releaseOlderLines).toHaveBeenCalledTimes(2);
    expect(readTimelinePosition(threadKey)?.atEnd).toBe(false);
  });

  it("stays while the reader is back", async () => {
    const client = await leaveScrolledUp(() => "released");
    const leave = trackOlderLinesReader(client, "t", threadKey);
    noteIdleReclaimCandidate("memory-watchdog");
    expect(client.releaseOlderLines).not.toHaveBeenCalled();
    leave();
    await settle();
    noteIdleReclaimCandidate("memory-watchdog");
    expect(client.releaseOlderLines).toHaveBeenCalledTimes(1);
  });

  it("asks again for a reader who left at the end while a page was loading", async () => {
    let answer: Answer = "loading";
    const client = { releaseOlderLines: vi.fn(() => answer) };
    const leave = trackOlderLinesReader(client, "t", threadKey);
    leave();
    await settle();
    answer = "released";
    noteIdleReclaimCandidate("memory-watchdog");
    expect(client.releaseOlderLines).toHaveBeenCalledTimes(2);
  });
});

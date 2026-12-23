import { beforeEach, describe, expect, it, vi } from "vitest";
import { rememberTimelinePosition } from "../components/chat/timelineScrollAnchoring.ts";
import { trackOlderLinesReader } from "./olderLinesReader.ts";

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

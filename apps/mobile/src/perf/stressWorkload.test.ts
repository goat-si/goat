import { afterEach, beforeAll, describe, expect, it, vi } from "vite-plus/test";

import { STREAM_BATCH_METRIC, exportPerfReport, setPerfTracingEnabled } from "./perfTrace";
import { replayStressWorkload, type StressReplayScheduler } from "./stressReplay";
import {
  STRESS_WORKLOAD_SHAPE,
  createStressWorkload,
  stressWorkloadFingerprint,
  type StressReplayEvent,
  type StressWorkload,
} from "./stressWorkload";

const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u;
const LONE_SURROGATE_UNITS = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/;

let workload: StressWorkload;
beforeAll(() => {
  workload = createStressWorkload();
});

function eventsOf<K extends StressReplayEvent["kind"]>(kind: K) {
  return workload.events.filter((event): event is Extract<StressReplayEvent, { kind: K }> => event.kind === kind);
}

describe("stress workload", () => {
  it("has the Part 12 shape", () => {
    const lines = workload.transcript.reduce((total, message) => total + message.text.split("\n").length, 0);
    expect(lines).toBe(STRESS_WORKLOAD_SHAPE.threadLines);
    expect(lines).toBe(28_000);
    expect(workload.transcript.every((message) => message.text.split("\n").length === message.lineCount)).toBe(true);
    expect(workload.children).toHaveLength(47);
    expect(workload.children.filter((child) => child.active)).toHaveLength(20);
    expect(new Set(eventsOf("tool.start").map((event) => event.toolId)).size).toBe(15);
    expect(eventsOf("tool.finish")).toHaveLength(15);
    expect(eventsOf("stream.chunk")).toHaveLength(100);
    expect(new Set(eventsOf("child.tick").map((event) => event.childId)).size).toBe(20);
    expect(new Set(eventsOf("bot.followedThread").map((event) => event.threadId))).toEqual(new Set(workload.followedThreadIds));
    expect(workload.followedThreadIds).toHaveLength(STRESS_WORKLOAD_SHAPE.followedThreads);
  });

  it("is deterministic per seed and pinned as a regression baseline", () => {
    expect(stressWorkloadFingerprint(createStressWorkload())).toBe(stressWorkloadFingerprint(workload));
    expect(stressWorkloadFingerprint(createStressWorkload(7))).not.toBe(stressWorkloadFingerprint(workload));
    // Changing the generator changes every baseline measured on it: update this pin deliberately.
    expect(stressWorkloadFingerprint(workload)).toBe(PINNED_FINGERPRINT);
  });

  it("orders events by time with a dense sequence", () => {
    workload.events.forEach((event, index) => {
      expect(event.seq).toBe(index);
      if (index > 0) expect(event.atMs).toBeGreaterThanOrEqual(workload.events[index - 1]?.atMs ?? 0);
    });
    expect(workload.durationMs).toBe(workload.events.at(-1)?.atMs);
  });

  it("streams chunks whose boundaries split UTF-16 sequences but whose text joins well formed", () => {
    const chunks = eventsOf("stream.chunk");
    let offset = 0;
    for (const chunk of chunks) {
      expect(chunk.utf16Offset).toBe(offset);
      offset += chunk.text.length;
    }
    expect(workload.streamedText).toBe(chunks.map((chunk) => chunk.text).join(""));
    expect(LONE_SURROGATE.test(workload.streamedText)).toBe(false);
    expect(workload.streamedText).toContain("\r\n");
    expect(workload.streamedText).toContain("\u1112\u1161\u11AB");
    expect(new Set(chunks.flatMap((chunk) => (chunk.splits === null ? [] : [chunk.splits])))).toEqual(
      new Set(["surrogate-pair", "zwj-sequence", "regional-indicator", "skin-tone", "variation-selector", "hangul-jamo", "combining-mark", "crlf", "tag-sequence", "keycap"]),
    );
    const surrogateSplit = chunks.find((chunk) => chunk.splits === "surrogate-pair");
    expect(surrogateSplit !== undefined && LONE_SURROGATE_UNITS.test(surrogateSplit.text)).toBe(true);
    expect(chunks.some((chunk) => chunk.text.trim() === "" && chunk.text.length > 0)).toBe(true);
    expect(/[\uAC00-\uD7A3]/.test(workload.streamedText)).toBe(true);
  });

  it("keeps every transcript line free of stray surrogates and carries Korean and emoji", () => {
    const transcript = workload.transcript.map((message) => message.text).join("\n");
    expect(LONE_SURROGATE.test(transcript)).toBe(false);
    expect(/[\uAC00-\uD7A3]/.test(transcript)).toBe(true);
    expect(transcript).toContain("\u{1F469}\u200D\u{1F469}\u200D\u{1F467}\u200D\u{1F466}");
  });
});

describe("stress replay", () => {
  afterEach(() => {
    setPerfTracingEnabled(false);
    vi.restoreAllMocks();
  });

  it("plays every event in order and records the frame-batch latency of every painted chunk group", async () => {
    let fakeNow = 0;
    vi.spyOn(performance, "now").mockImplementation(() => fakeNow);
    const frames: Array<() => void> = [];
    // A frame paints 4 ms after the events it follows: before the replay waits for its next event, or on a
    // microtask when the replay applies the next group at once (those chunks then share the batch).
    const paintPending = () => {
      if (frames.length === 0) return;
      fakeNow += 4;
      for (const callback of frames.splice(0)) callback();
    };
    const scheduler: StressReplayScheduler = {
      wait: async (ms) => {
        paintPending();
        fakeNow += ms;
      },
      afterPaint: (callback) => {
        frames.push(callback);
        queueMicrotask(paintPending);
      },
    };
    setPerfTracingEnabled(true);
    const seen: Array<number> = [];
    const result = await replayStressWorkload(workload, (event) => seen.push(event.seq), { scheduler });
    expect(seen).toEqual(workload.events.map((event) => event.seq));
    expect(result).toMatchObject({ events: workload.events.length, streamChunks: 100 });
    const report = exportPerfReport();
    expect(report.stream.chunks).toBe(100);
    expect(report.stream.batches).toBeGreaterThan(0);
    expect(report.metrics[STREAM_BATCH_METRIC]).toMatchObject({ count: report.stream.batches, max: 4, overBudget: 0 });
  });

  it("records nothing while tracing is off", async () => {
    const scheduler: StressReplayScheduler = { wait: async () => {}, afterPaint: (callback) => queueMicrotask(callback) };
    const result = await replayStressWorkload(workload, () => {}, { scheduler, speed: 1000 });
    expect(result.streamChunks).toBe(100);
    expect(exportPerfReport().stream.chunks).toBe(0);
  });
});

/** createStressWorkload() with the default seed; see "is deterministic per seed and pinned as a regression baseline". */
const PINNED_FINGERPRINT = "004178b7";

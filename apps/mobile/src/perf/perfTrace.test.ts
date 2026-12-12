import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import {
  STREAM_BATCH_METRIC,
  beginNavMark,
  exportPerfReport,
  isPerfTracingEnabled,
  markNavPainted,
  noteStreamChunk,
  noteStreamFramePainted,
  recordPerfLatency,
  resetPerfTrace,
  setPerfTracingEnabled,
} from "./perfTrace";

let fakeNow = 0;
const clock = vi.spyOn(performance, "now");

beforeEach(() => {
  fakeNow = 1_000;
  clock.mockImplementation(() => fakeNow);
});

afterEach(() => {
  setPerfTracingEnabled(false);
  clock.mockReset();
});

describe("perf trace while off", () => {
  it("reads no clock and keeps nothing", () => {
    expect(isPerfTracingEnabled()).toBe(false);
    beginNavMark("NAV-02");
    markNavPainted("NAV-02");
    noteStreamChunk();
    noteStreamFramePainted();
    recordPerfLatency("route:thread", 12);
    expect(clock).not.toHaveBeenCalled();
    const report = exportPerfReport();
    expect(report.enabled).toBe(false);
    expect(report.metrics["NAV-02"]?.count).toBe(0);
    expect(Object.keys(report.metrics)).toEqual(["NAV-01", "NAV-02", "NAV-03", "NAV-04", STREAM_BATCH_METRIC]);
  });
});

describe("perf trace while on", () => {
  beforeEach(() => setPerfTracingEnabled(true));

  it("records tap-to-paint per navigation mark", () => {
    beginNavMark("NAV-03");
    fakeNow += 42;
    markNavPainted("NAV-03");
    beginNavMark("NAV-04", 2_000);
    markNavPainted("NAV-04", 2_007.5);
    const report = exportPerfReport();
    expect(report.metrics["NAV-03"]).toMatchObject({ count: 1, p50: 42, abandoned: 0 });
    expect(report.metrics["NAV-04"]).toMatchObject({ count: 1, p99: 7.5, budgetMs: null, overBudget: null });
  });

  it("abandons a mark replaced before paint and one open past the timeout", () => {
    beginNavMark("NAV-02", 0);
    beginNavMark("NAV-02", 100);
    markNavPainted("NAV-02", 130);
    beginNavMark("NAV-01", 0);
    markNavPainted("NAV-01", 10_001);
    markNavPainted("NAV-01", 10_002);
    const report = exportPerfReport();
    expect(report.metrics["NAV-02"]).toMatchObject({ count: 1, p50: 30, abandoned: 1 });
    expect(report.metrics["NAV-01"]).toMatchObject({ count: 0, abandoned: 1 });
  });

  it("lists marks still open at capture", () => {
    beginNavMark("NAV-04", 0);
    beginNavMark("NAV-01", 0);
    expect(exportPerfReport().openNavMarks).toEqual(["NAV-01", "NAV-04"]);
    markNavPainted("NAV-04", 20);
    expect(exportPerfReport().openNavMarks).toEqual(["NAV-01"]);
  });

  it("measures each frame batch from its earliest chunk", () => {
    noteStreamChunk(0);
    noteStreamChunk(3);
    noteStreamChunk(5);
    noteStreamFramePainted(9);
    noteStreamFramePainted(20);
    noteStreamChunk(30);
    noteStreamFramePainted(34);
    noteStreamChunk(40);
    noteStreamFramePainted(57);
    const report = exportPerfReport();
    // Budget: two 120 Hz frames (16.67 ms), since the paint end point sits at least one frame after the chunk.
    expect(report.metrics[STREAM_BATCH_METRIC]).toMatchObject({ count: 3, min: 4, max: 17, overBudget: 1 });
    expect(report.metrics[STREAM_BATCH_METRIC]?.budgetMs).toBeCloseTo(16.667, 2);
    expect(report.stream).toEqual({ chunks: 5, batches: 3, maxChunksPerBatch: 3 });
  });

  it("exports JSON-ready reports with extra metrics, context and the percentile method", () => {
    recordPerfLatency("route:thread", 16);
    const report = exportPerfReport({ device: "iPhone" });
    const parsed = JSON.parse(JSON.stringify(report)) as typeof report;
    expect(parsed).toMatchObject({
      schema: "goat.mobile.perf.v1",
      enabled: true,
      percentileMethod: "nearest-rank",
      ringCapacity: 2048,
      context: { device: "iPhone" },
    });
    expect(parsed.metrics["route:thread"]).toMatchObject({ count: 1, p99: 16, p99Reliable: false });
  });

  it("drops samples on reset and when turned off", () => {
    recordPerfLatency("route:bot", 5);
    resetPerfTrace();
    expect(exportPerfReport().metrics["route:bot"]).toBeUndefined();
    expect(isPerfTracingEnabled()).toBe(true);
    recordPerfLatency("route:bot", 5);
    setPerfTracingEnabled(false);
    setPerfTracingEnabled(true);
    expect(exportPerfReport().metrics["route:bot"]).toBeUndefined();
  });
});

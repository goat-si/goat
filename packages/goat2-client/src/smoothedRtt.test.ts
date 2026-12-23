import { describe, expect, it } from "vitest";
import { SmoothedRtt, wakeProbeTimeoutMs } from "./smoothedRtt.ts";

describe("SmoothedRtt", () => {
  it("starts with the first sample and then moves an eighth of the way", () => {
    const rtt = new SmoothedRtt();
    expect(rtt.ms).toBeNull();
    expect(rtt.answered(rtt.sent(1000), 1080)).toBe(80);
    expect(rtt.ms).toBe(80);
    rtt.answered(rtt.sent(2000), 2160);
    expect(rtt.ms).toBe(90);
  });

  it("counts a pong once, only for its own ping, and never as less than 1 ms", () => {
    const rtt = new SmoothedRtt();
    const id = rtt.sent(5);
    expect(rtt.answered(id + 1, 9)).toBeNull();
    expect(rtt.answered(id, 5)).toBe(1);
    expect(rtt.answered(id, 500)).toBeNull();
    expect(rtt.ms).toBe(1);
  });

  it("ignores answers from an ended connection and forgets everything for another host", () => {
    const rtt = new SmoothedRtt();
    rtt.answered(rtt.sent(0), 40);
    const id = rtt.sent(100);
    rtt.connectionLost();
    expect(rtt.answered(id, 9000)).toBeNull();
    expect(rtt.ms).toBe(40);
    rtt.reset();
    expect(rtt.ms).toBeNull();
  });

  it("bounds the pings that wait", () => {
    const rtt = new SmoothedRtt();
    const first = rtt.sent(0);
    for (let i = 0; i < 8; i++) rtt.sent(1);
    expect(rtt.answered(first, 10)).toBeNull();
  });
});

describe("wakeProbeTimeoutMs", () => {
  it.each([
    [null, 1000],
    [10, 1000],
    [400, 1600],
    [750, 3000],
    [9000, 3000],
  ])("waits four round trips within 1 to 3 s (%s)", (srtt, expected) => {
    expect(wakeProbeTimeoutMs(srtt)).toBe(expected);
  });
});

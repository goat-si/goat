// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";

afterEach(() => {
  vi.resetModules();
});

describe("scheduleMarkdownPrewarm", () => {
  it("asks for one idle callback however often it is called, and starts no timer", async () => {
    const { scheduleMarkdownPrewarm } = await import("./markdownPrewarm.ts");
    const requestIdleCallback = vi.fn();
    const setTimeout = vi.fn();
    const run = vi.fn(async () => undefined);
    expect(scheduleMarkdownPrewarm(run, { requestIdleCallback, setTimeout })).toBe(true);
    expect(scheduleMarkdownPrewarm(run, { requestIdleCallback, setTimeout })).toBe(false);
    expect(scheduleMarkdownPrewarm(run, { requestIdleCallback, setTimeout })).toBe(false);
    expect(requestIdleCallback).toHaveBeenCalledTimes(1);
    expect(requestIdleCallback.mock.calls[0]?.[1]).toEqual({ timeout: 4_000 });
    expect(setTimeout).not.toHaveBeenCalled();
    expect(run).not.toHaveBeenCalled();

    requestIdleCallback.mock.calls[0]?.[0]();
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("falls back to a single timeout where requestIdleCallback is missing, and swallows a failed warm-up", async () => {
    const { scheduleMarkdownPrewarm } = await import("./markdownPrewarm.ts");
    const setTimeout = vi.fn();
    const run = vi.fn(async () => {
      throw new Error("offline");
    });
    expect(scheduleMarkdownPrewarm(run, { setTimeout })).toBe(true);
    expect(setTimeout).toHaveBeenCalledTimes(1);
    setTimeout.mock.calls[0]?.[0]();
    await Promise.resolve();
    expect(run).toHaveBeenCalledTimes(1);
  });
});

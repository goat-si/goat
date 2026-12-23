import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installStreamHarness, openStream, refusalResponse } from "./testing/streamHarness.ts";

// B1: a refused socket upgrade closes with 1006 whether the ticket expired or the hub is gone.
describe("device stream ticket refresh", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  /** Opens a stream the way the panel does: every refresh ends the session and opens another one. */
  const openPanel = (harness: ReturnType<typeof installStreamHarness>, platform: "ios" | "android", deviceId: string) => {
    const refreshedAt: number[] = [];
    let client = openStream(harness, { platform, deviceId, ticket: "ticket-0" }, () => {});
    const open = () => {
      client = openStream(harness, { platform, deviceId, ticket: `ticket-${refreshedAt.length}` }, () => {
        refreshedAt.push(Date.now());
        queueMicrotask(open);
      });
      client.start();
    };
    open();
    return { refreshedAt, stop: () => client.stop() };
  };

  it.each(["ios", "android"] as const)(
    "mints at most one ticket per 30 s across sessions while the hub is unreachable (%s)",
    async (platform) => {
      const harness = installStreamHarness();
      harness.answers = { avcc: () => "offline", mjpeg: () => "offline", screenshot: () => "offline", api: () => "offline", webrtc: () => "offline" };
      harness.onSocket = (socket) => socket.drop(1006);
      const panel = openPanel(harness, platform, `b1-loop-${platform}`);
      await vi.advanceTimersByTimeAsync(95_000);
      panel.stop();
      expect(panel.refreshedAt.length).toBeGreaterThan(0);
      expect(panel.refreshedAt.length).toBeLessThanOrEqual(4);
      panel.refreshedAt.slice(1).forEach((at, index) => {
        expect(at - (panel.refreshedAt[index] ?? 0)).toBeGreaterThanOrEqual(30_000);
      });
    },
  );

  it.each(["ios", "android"] as const)(
    "keeps the ticket and the session when the hub answers 503, and connects once it is back (%s)",
    async (platform) => {
      const harness = installStreamHarness();
      const gone = () => new Response("Device hub is not running", { status: 503 });
      harness.answers = { avcc: gone, mjpeg: gone, screenshot: gone, api: gone, webrtc: gone };
      let running = false;
      harness.onSocket = (socket) => (running ? socket.open() : socket.drop(1006));
      const panel = openPanel(harness, platform, `b1-gone-${platform}`);
      await vi.advanceTimersByTimeAsync(120_000);
      expect(panel.refreshedAt).toEqual([]);
      expect(harness.events).not.toContain("error");
      // Slower than once a second, and never given up.
      expect(harness.sockets.length).toBeLessThan(20);
      running = true;
      await vi.advanceTimersByTimeAsync(20_000);
      expect(harness.sockets.at(-1)?.readyState).toBe(1);
      panel.stop();
      expect(vi.getTimerCount()).toBe(0);
    },
  );

  it.each([1008, 4401])("still reports close code %s as unauthorized, also right after a refresh", async (code) => {
    const harness = installStreamHarness();
    harness.onSocket = (socket) => socket.drop(code);
    for (let session = 1; session <= 2; session++) {
      openStream(harness, { platform: "android", deviceId: `b1-code-${code}`, ticket: "ticket" }).start();
      await vi.advanceTimersByTimeAsync(10);
      expect(harness.events.filter((event) => event === "unauthorized")).toHaveLength(session);
    }
  });

  it("does not loop on a hub that keeps answering 401 to a new ticket", async () => {
    const harness = installStreamHarness();
    const refused = () => refusalResponse(401, { code: "unauthorized" });
    harness.answers = { avcc: refused, mjpeg: refused, screenshot: refused, api: refused, webrtc: refused };
    harness.onSocket = (socket) => socket.drop(1006);
    const panel = openPanel(harness, "ios", "b1-401");
    await vi.advanceTimersByTimeAsync(20_000);
    panel.stop();
    expect(panel.refreshedAt).toHaveLength(1);
  });
});

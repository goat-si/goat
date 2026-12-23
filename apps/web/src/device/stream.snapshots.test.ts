import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { avccStreamResponse } from "./stream.testkit.ts";
import {
  AVCC_PICTURE,
  installStreamHarness,
  mjpegResponse,
  openStream,
  refusalResponse,
  snapshotResponse,
} from "./testing/streamHarness.ts";

// B2: an outage shows snapshots from the hub while live video keeps retrying.
describe("device stream snapshots", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  /** Runs a silent iOS stream until snapshots cover for it: 15 s of AVCC, then 8 s of MJPEG. */
  /** The canvas is emptied once on the way: MJPEG was on screen before the snapshots. */
  const untilSnapshots = async (harness: ReturnType<typeof installStreamHarness>, deviceId = "sim") => {
    const client = openStream(harness, { platform: "ios", deviceId });
    client.start();
    await vi.advanceTimersByTimeAsync(23_100);
    return client;
  };

  it("tries MJPEG on iOS, then shows snapshots, instead of ending in an error", async () => {
    const harness = installStreamHarness();
    const client = openStream(harness, { platform: "ios", deviceId: "SIM 1" });
    client.start();
    await vi.advanceTimersByTimeAsync(15_100);
    expect(harness.events).toEqual(["connecting", "canvas", "connecting", "mjpeg"]);
    await vi.advanceTimersByTimeAsync(8_000);
    expect(harness.events.slice(4)).toEqual(["cleared", "canvas", "snapshots on", "connecting", "streaming"]);
    expect(harness.of("screenshot")[0]?.url).toBe(
      "http://hub.test/api/device-hub/vendor/serve-sim/api/screenshot?device=SIM%201",
    );
    expect(harness.drawn).toEqual(["cleared", "shot"]);
    client.stop();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("retries live video after 15, 30 and then every 60 s", async () => {
    const harness = installStreamHarness();
    const gone = () => new Response("Device hub is not running", { status: 503 });
    harness.answers.avcc = gone;
    harness.answers.mjpeg = gone;
    const client = await untilSnapshots(harness);
    const before = harness.of("avcc").length;
    await vi.advanceTimersByTimeAsync(240_000);
    const at = harness.of("avcc").slice(before - 1).map((request) => request.at);
    const gaps = at.slice(2).map((time, index) => time - (at[index + 1] ?? 0));
    expect(gaps).toEqual([30_000, 60_000, 60_000, 60_000]);
    expect(harness.events).not.toContain("error");
    client.stop();
  });

  it("lets live video take over on its first frame and drops the snapshot in flight", async () => {
    const harness = installStreamHarness();
    const client = await untilSnapshots(harness);
    let releaseDecode = () => {};
    harness.decodeGate = new Promise((resolve) => (releaseDecode = resolve));
    harness.answers.avcc = () => avccStreamResponse([AVCC_PICTURE]);
    await vi.advanceTimersByTimeAsync(16_000);
    expect(harness.events.slice(-2)).toEqual(["snapshots off", "streaming"]);
    releaseDecode();
    const requests = harness.of("screenshot").length;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(harness.drawn.at(-1)).toBe("live");
    expect(harness.of("screenshot")).toHaveLength(requests);
    client.stop();
  });

  it("brings MJPEG back from behind the snapshots without blanking them first", async () => {
    const harness = installStreamHarness();
    const client = await untilSnapshots(harness);
    harness.events.length = 0;
    const feed = mjpegResponse();
    harness.answers.avcc = () => new Response(null, { status: 500 });
    harness.answers.mjpeg = () => feed.response;
    await vi.advanceTimersByTimeAsync(16_000);
    expect(harness.events).toEqual([]);
    feed.push("one");
    await vi.advanceTimersByTimeAsync(10);
    expect(harness.events).toEqual(["mjpeg"]);
    client.stop();
  });

  it("shows snapshots on Android and keeps the input socket", async () => {
    const harness = installStreamHarness();
    harness.onSocket = (socket) => socket.open();
    const client = openStream(harness, { platform: "android", deviceId: "emulator-5554" });
    client.start();
    await vi.advanceTimersByTimeAsync(15_100);
    expect(harness.events).toEqual(["connecting", "snapshots on", "connecting", "streaming"]);
    expect(harness.of("screenshot")[0]?.url).toBe(
      "http://hub.test/api/device-hub/vendor/serve-emu/api/screenshot?device=emulator-5554",
    );
    expect(harness.sockets).toHaveLength(1);
    client.pressButton("back");
    expect(harness.sockets[0]?.sent.at(-1)).toBe('{"type":"back"}');
    await vi.advanceTimersByTimeAsync(15_100);
    expect(harness.sockets).toHaveLength(2);
    client.stop();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("shows snapshots with working input on Android without WebCodecs", async () => {
    const harness = installStreamHarness({ webCodecs: false });
    harness.onSocket = (socket) => socket.open();
    const client = openStream(harness, { platform: "android", deviceId: "emulator-5554" });
    client.start();
    await vi.advanceTimersByTimeAsync(1_100);
    expect(harness.events).toEqual(["connecting", "snapshots on", "connecting", "streaming"]);
    expect(harness.sockets.map((socket) => socket.url)).toEqual([expect.stringContaining("video=0")]);
    client.stop();
  });

  it("shows snapshots with working input when Android video cannot be decoded, without probing every packet", async () => {
    const harness = installStreamHarness();
    const isConfigSupported = vi.fn(async () => ({ supported: false }));
    Object.assign(globalThis.VideoDecoder, { isConfigSupported });
    harness.onSocket = (socket) => socket.open();
    const client = openStream(harness, { platform: "android", deviceId: "emulator-5554" });
    client.start();
    await vi.advanceTimersByTimeAsync(10);
    const keyframe = Uint8Array.of(0, 0, 0, 1, 0x67, 0x64, 0x00, 0x33, 0, 0, 0, 1, 0x65, 0xaa).buffer;
    for (let index = 0; index < 5; index++) {
      harness.sockets[0]?.onmessage?.({ data: keyframe });
      await vi.advanceTimersByTimeAsync(10);
    }
    // One hardware and one software probe, then the socket carries only input.
    expect(isConfigSupported).toHaveBeenCalledTimes(2);
    expect(harness.sockets.at(-1)?.url).toContain("video=0");
    expect(harness.events.at(-1)).toBe("streaming");
    expect(harness.events).not.toContain("error");
    client.stop();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("sends one request at a time, gives up on it after 10 s and slows down while idle", async () => {
    const harness = installStreamHarness();
    harness.answers.screenshot = () => "hang";
    const client = await untilSnapshots(harness);
    await vi.advanceTimersByTimeAsync(9_000);
    expect(harness.of("screenshot")).toHaveLength(1);
    expect(harness.of("screenshot")[0]?.signal?.aborted).toBe(false);
    harness.answers.screenshot = () => snapshotResponse("shot");
    await vi.advanceTimersByTimeAsync(1_100);
    expect(harness.of("screenshot")[0]?.signal?.aborted).toBe(true);
    await vi.advanceTimersByTimeAsync(20_000);
    const at = harness.of("screenshot").slice(1, 6).map((request) => request.at);
    expect(at.slice(1).map((time, index) => time - (at[index] ?? 0))).toEqual([1_500, 2_500, 4_000, 4_000]);
    client.stop();
  });

  it("sends nothing while the tab is hidden and nothing after stop", async () => {
    const harness = installStreamHarness();
    const client = await untilSnapshots(harness);
    harness.answers.screenshot = () => "hang";
    await vi.advanceTimersByTimeAsync(1_600);
    const inFlight = harness.of("screenshot").at(-1);
    harness.setHidden(true);
    expect(inFlight?.signal?.aborted).toBe(true);
    const count = harness.of("screenshot").length;
    await vi.advanceTimersByTimeAsync(60_000);
    expect(harness.of("screenshot")).toHaveLength(count);

    let releaseDecode = () => {};
    harness.decodeGate = new Promise((resolve) => (releaseDecode = resolve));
    harness.answers.screenshot = () => snapshotResponse("late");
    harness.setHidden(false);
    await vi.advanceTimersByTimeAsync(10);
    expect(harness.of("screenshot")).toHaveLength(count + 1);
    client.stop();
    releaseDecode();
    await vi.advanceTimersByTimeAsync(30_000);
    expect(harness.of("screenshot")).toHaveLength(count + 1);
    expect(harness.drawn).not.toContain("late");
  });

  it.each([
    [403, { code: "secure_screen_active" }, "privacy"],
    [409, { code: "privacy_curtain_active" }, "privacy"],
    [423, { code: "device_locked" }, "locked"],
    [503, { code: "lock_state_unknown" }, "lock_unknown"],
    [502, { code: "device_operation_failed", reason: "device_locked" }, "locked"],
  ])("clears the old picture when a snapshot is refused with %s %o, and says why", async (status, body, curtain) => {
    const harness = installStreamHarness();
    const client = await untilSnapshots(harness);
    expect(harness.drawn).toEqual(["cleared", "shot"]);
    harness.answers.screenshot = () => refusalResponse(status, body);
    await vi.advanceTimersByTimeAsync(1_600);
    expect(harness.drawn).toEqual(["cleared", "shot", "cleared"]);
    expect(harness.events.at(-1)).toBe("connecting");
    expect(harness.curtains).toEqual([curtain]);
    harness.answers.screenshot = () => snapshotResponse("unlocked");
    await vi.advanceTimersByTimeAsync(3_100);
    expect(harness.drawn.at(-1)).toBe("unlocked");
    expect(harness.curtains).toEqual([curtain, null]);
    expect(harness.events.at(-1)).toBe("streaming");
    client.stop();
  });

  it("shows a turned simulator's upright snapshot in the space of its live video", async () => {
    const drawn: string[] = [];
    vi.stubGlobal("OffscreenCanvas", class {
      name = "turned";
      readonly width: number;
      readonly height: number;
      constructor(width: number, height: number) {
        this.width = width;
        this.height = height;
      }
      getContext = () => ({ setTransform: () => {}, drawImage: () => drawn.push(`${this.width}x${this.height}`) });
    });
    const harness = installStreamHarness();
    harness.onSocket = (socket) => socket.open();
    vi.stubGlobal("createImageBitmap", async () => ({ name: "upright", width: 844, height: 390, close: () => {} }));
    const client = await untilSnapshots(harness);
    const config = new TextEncoder().encode(JSON.stringify({ width: 390, height: 844, orientation: "landscape_left" }));
    harness.sockets[0]?.onmessage?.({ data: Uint8Array.of(0x82, ...config).buffer });
    await vi.advanceTimersByTimeAsync(4_100);
    expect(harness.drawn.at(-1)).toBe("turned");
    expect(drawn.at(-1)).toBe("390x844");
    client.stop();
  });

  it("drops the explanation when the device stops answering or the stream starts over", async () => {
    const harness = installStreamHarness();
    const client = await untilSnapshots(harness);
    harness.answers.screenshot = () => refusalResponse(423, {});
    await vi.advanceTimersByTimeAsync(1_600);
    harness.answers.screenshot = () => new Response("gone", { status: 503 });
    await vi.advanceTimersByTimeAsync(7_000);
    expect(harness.curtains).toEqual(["locked", null]);
    harness.answers.screenshot = () => refusalResponse(423, {});
    await vi.advanceTimersByTimeAsync(11_000);
    expect(harness.curtains).toEqual(["locked", null, "locked"]);
    client.stop();
    client.start();
    expect(harness.curtains).toEqual(["locked", null, "locked", null]);
    client.stop();
  });

  it("keeps the last picture through one failed snapshot and removes it at the second", async () => {
    const harness = installStreamHarness();
    const client = await untilSnapshots(harness);
    harness.answers.screenshot = () => new Response("Device hub is not running", { status: 503 });
    await vi.advanceTimersByTimeAsync(1_600);
    expect(harness.drawn).toEqual(["cleared", "shot"]);
    expect(harness.events.at(-1)).toBe("streaming");
    await vi.advanceTimersByTimeAsync(3_100);
    expect(harness.drawn).toEqual(["cleared", "shot", "cleared"]);
    expect(harness.events.slice(-2)).toEqual(["cleared", "connecting"]);
    harness.answers.screenshot = () => snapshotResponse("back");
    await vi.advanceTimersByTimeAsync(10_100);
    expect(harness.drawn.at(-1)).toBe("back");
    expect(harness.events.at(-1)).toBe("streaming");
    client.stop();
  });

  it("stops the snapshots when the Duo panels take the screen over", async () => {
    const harness = installStreamHarness();
    harness.onSocket = (socket) => socket.open();
    const client = await untilSnapshots(harness);
    const config = new TextEncoder().encode(
      JSON.stringify({ width: 390, height: 844, orientation: "portrait", supportsHingeAngle: true }),
    );
    harness.sockets[0]?.onmessage?.({ data: Uint8Array.of(0x82, ...config).buffer });
    const panel = { present: () => true };
    client.setDuoPanels({ cover: panel, inner: panel });
    expect(harness.events.at(-1)).toBe("snapshots off");
    const requests = harness.of("screenshot").length;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(harness.of("screenshot")).toHaveLength(requests);
    client.stop();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("still ends a fixed Duo panel feed in an error, so the panel returns to the main feed", async () => {
    const harness = installStreamHarness();
    openStream(harness, { platform: "ios", deviceId: "duo", panelId: 1, videoOnly: true }).start();
    await vi.advanceTimersByTimeAsync(15_100);
    expect(harness.events.at(-1)).toBe("error");
    expect(harness.of("screenshot")).toEqual([]);
  });
});

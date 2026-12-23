import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { avccStreamResponse } from "./stream.testkit.ts";
import {
  AVCC_PICTURE,
  FakeMjpegImage,
  installStreamHarness,
  mjpegPart,
  mjpegResponse,
  openStream,
  refusalResponse,
} from "./testing/streamHarness.ts";
import { MjpegPartParser } from "./streamMjpeg.ts";

describe("MJPEG framing", () => {
  it("finds the pictures however the bytes are split", async () => {
    const parser = new MjpegPartParser();
    const pictures: string[] = [];
    for (const byte of [...mjpegPart("one"), ...mjpegPart("two")]) {
      const picture = parser.push(Uint8Array.of(byte));
      if (picture) pictures.push(await picture.text());
    }
    expect(pictures).toEqual([expect.stringContaining("one"), expect.stringContaining("two")]);
  });

  it("keeps only the newest of several pictures", async () => {
    const picture = new MjpegPartParser().push(new Uint8Array([...mjpegPart("one"), ...mjpegPart("two")]));
    expect(await picture?.text()).toContain("two");
  });

  it("refuses a part without a usable length, and a header without an end", () => {
    const text = (value: string) => new TextEncoder().encode(value);
    expect(() => new MjpegPartParser().push(text("--frame\r\n\r\nabc"))).toThrow();
    expect(() => new MjpegPartParser().push(text("--frame\r\nContent-Length: 99999999\r\n\r\n"))).toThrow();
    expect(() => new MjpegPartParser().push(new Uint8Array(17 * 1024))).toThrow();
  });
});

const asImage = (image: FakeMjpegImage) => image as unknown as HTMLImageElement;

/** The input socket first wakes the helper with one MJPEG request of its own; `answer` is for the picture feed. */
const answerFeed = (harness: ReturnType<typeof installStreamHarness>, answer: () => Response | "offline") => {
  harness.answers.mjpeg = () => (harness.of("mjpeg").length === 1 ? "hang" : answer());
};

describe("iOS Simulator stalls and MJPEG recovery", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  // B3
  it("falls back to MJPEG on the fourth stall in a row, after a working picture", async () => {
    const harness = installStreamHarness();
    harness.answers.avcc = () => avccStreamResponse([AVCC_PICTURE]);
    const client = openStream(harness, { platform: "ios", deviceId: "b3" });
    client.start();
    await vi.advanceTimersByTimeAsync(10);
    expect(harness.events.at(-1)).toBe("streaming");
    // The feed goes on, and the decoder gives nothing back: each new subscription stalls after 8 s.
    harness.decodes = false;
    // The silent feed is reopened after 15 s and a 1 s wait.
    await vi.advanceTimersByTimeAsync(16_100);
    const subscriptions = harness.of("avcc").length;
    await vi.advanceTimersByTimeAsync(3 * 8_200);
    expect(harness.of("avcc")).toHaveLength(subscriptions + 3);
    expect(harness.events).not.toContain("mjpeg");
    await vi.advanceTimersByTimeAsync(8_200);
    expect(harness.events).toContain("mjpeg");
    client.stop();
  });

  it("forgets earlier stalls once the decoder gives a picture back", async () => {
    const harness = installStreamHarness();
    let subscription = 0;
    // Every third subscription works, so no run of stalls reaches four.
    harness.answers.avcc = () => {
      harness.decodes = subscription++ % 3 === 0;
      return avccStreamResponse([AVCC_PICTURE]);
    };
    const client = openStream(harness, { platform: "ios", deviceId: "b3-reset" });
    client.start();
    await vi.advanceTimersByTimeAsync(180_000);
    expect(subscription).toBeGreaterThan(12);
    expect(harness.events).not.toContain("mjpeg");
    client.stop();
  });

  /** An iOS stream already on MJPEG: AVCC is silent, and MJPEG answers with `answer`. */
  const onMjpeg = async (harness: ReturnType<typeof installStreamHarness>, image = new FakeMjpegImage()) => {
    const client = openStream(harness, { platform: "ios", deviceId: "b4" });
    client.start();
    await vi.advanceTimersByTimeAsync(15_010);
    client.setMjpegImage(asImage(image));
    await vi.advanceTimersByTimeAsync(10);
    return client;
  };

  // B4
  it.each(["end", "fail"] as const)("retries an MJPEG stream that %ss after its first frame, then shows snapshots", async (how) => {
    const harness = installStreamHarness();
    const feed = mjpegResponse("one");
    answerFeed(harness, () => feed.response);
    const client = await onMjpeg(harness);
    expect(harness.events.at(-1)).toBe("streaming");
    const before = harness.of("mjpeg").length;
    harness.answers.mjpeg = () => "offline";
    feed[how]();
    const brokeAt = Date.now();
    await vi.advanceTimersByTimeAsync(7_100);
    const retries = harness.of("mjpeg").slice(before).map((request) => request.at - brokeAt);
    expect(retries).toEqual([1_000, 3_000, 7_000]);
    // The canvas under the MJPEG picture is older than it, so it is emptied before it shows again.
    expect(harness.events.slice(-5)).toEqual(["cleared", "canvas", "snapshots on", "connecting", "streaming"]);
    expect(harness.drawn).toEqual(["cleared", "shot"]);
    expect(harness.events).not.toContain("error");
    client.stop();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps a current snapshot when an MJPEG attempt behind it breaks before its first picture", async () => {
    const harness = installStreamHarness();
    answerFeed(harness, () => "offline");
    const client = await onMjpeg(harness);
    await vi.advanceTimersByTimeAsync(7_100);
    expect(harness.events.at(-1)).toBe("streaming");
    const [drawn, reported] = [harness.drawn.length, harness.events.length];
    harness.answers.mjpeg = () => mjpegResponse("broken").response;
    for (let step = 0; step < 600 && !harness.events.includes("mjpeg", reported); step++) await vi.advanceTimersByTimeAsync(100);
    // The panel shows a new image element for each MJPEG stream.
    const image = new FakeMjpegImage(false);
    client.setMjpegImage(asImage(image));
    expect(image.sources).toHaveLength(1);
    image.emit("error");
    expect(harness.events.at(-1)).toBe("canvas");
    expect(harness.drawn.slice(drawn)).not.toContain("cleared");
    client.stop();
  });

  it("empties the canvas from before MJPEG when the stream starts over", async () => {
    const harness = installStreamHarness();
    answerFeed(harness, () => mjpegResponse("one").response);
    const client = await onMjpeg(harness);
    client.stop();
    expect(harness.drawn).toEqual([]);
    client.start();
    expect(harness.drawn).toEqual(["cleared"]);
    client.stop();
  });

  it("picks the stream up again when a retry works", async () => {
    const harness = installStreamHarness();
    const first = mjpegResponse("one");
    answerFeed(harness, () => first.response);
    const client = openStream(harness, { platform: "ios", deviceId: "b4-again", preferMjpeg: true });
    client.start();
    await vi.advanceTimersByTimeAsync(10);
    const image = new FakeMjpegImage();
    client.setMjpegImage(asImage(image));
    await vi.advanceTimersByTimeAsync(10);
    const second = mjpegResponse("two");
    harness.answers.mjpeg = () => second.response;
    first.end();
    await vi.advanceTimersByTimeAsync(1_100);
    expect(harness.events.slice(-2)).toEqual(["connecting", "streaming"]);
    expect(harness.events).not.toContain("snapshots on");
    client.stop();
  });

  it("switches to WebRTC when the hub answers MJPEG with 409", async () => {
    const harness = installStreamHarness();
    const video = { style: {}, setAttribute: () => {}, remove: () => {} };
    vi.stubGlobal("document", {
      hidden: false,
      addEventListener: () => {},
      removeEventListener: () => {},
      createElement: () => video,
      body: { append: () => {} },
    });
    vi.stubGlobal("RTCRtpReceiver", { getCapabilities: () => ({ codecs: [] }) });
    vi.stubGlobal(
      "RTCPeerConnection",
      class {
        constructor() {
          harness.events.push("webrtc");
        }
        addTransceiver() {}
        createOffer = () => new Promise(() => {});
        close() {}
      },
    );
    answerFeed(harness, () => refusalResponse(409, { error: "stream_transport_locked", transport: "webrtc" }));
    const client = openStream(harness, { platform: "ios", deviceId: "b4-409", preferMjpeg: true });
    client.start();
    await vi.advanceTimersByTimeAsync(10);
    expect(harness.events).toContain("webrtc");
    expect(harness.events).not.toContain("error");
    client.stop();
  });

  it("decodes one MJPEG frame at a time and skips to the newest", async () => {
    const harness = installStreamHarness();
    const feed = mjpegResponse("first");
    answerFeed(harness, () => feed.response);
    const image = new FakeMjpegImage(false);
    const client = openStream(harness, { platform: "ios", deviceId: "b4-latest", preferMjpeg: true });
    client.start();
    await vi.advanceTimersByTimeAsync(10);
    client.setMjpegImage(asImage(image));
    for (let index = 0; index < 30; index++) feed.push(`frame ${index}`);
    await vi.advanceTimersByTimeAsync(10);
    expect(image.sources).toHaveLength(1);
    image.load();
    expect(image.sources).toHaveLength(2);
    image.load();
    expect(image.sources).toHaveLength(2);
    client.stop();
  });

  it("reopens a stream that went quiet and keeps the picture meanwhile", async () => {
    const harness = installStreamHarness();
    harness.answers.mjpeg = () => mjpegResponse("still").response;
    const client = openStream(harness, { platform: "ios", deviceId: "b4-quiet", preferMjpeg: true });
    client.start();
    await vi.advanceTimersByTimeAsync(10);
    client.setMjpegImage(asImage(new FakeMjpegImage()));
    await vi.advanceTimersByTimeAsync(10);
    const before = harness.of("mjpeg").length;
    await vi.advanceTimersByTimeAsync(95_000);
    expect(harness.of("mjpeg")).toHaveLength(before + 3);
    expect(harness.events.at(-1)).toBe("streaming");
    expect(harness.events).not.toContain("snapshots on");
    client.stop();
  });
});

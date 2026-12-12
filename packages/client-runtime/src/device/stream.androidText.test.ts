import { afterEach, expect, it, vi } from "vite-plus/test";
import { createDeviceStreamClient } from "./stream.ts";

const origWebSocket = globalThis.WebSocket;
const origFetch = globalThis.fetch;
const origVideoDecoder = globalThis.VideoDecoder;
const origEncodedVideoChunk = globalThis.EncodedVideoChunk;
afterEach(() => {
  globalThis.WebSocket = origWebSocket;
  globalThis.fetch = origFetch;
  globalThis.VideoDecoder = origVideoDecoder;
  globalThis.EncodedVideoChunk = origEncodedVideoChunk;
});

// Android text goes out as JSON "text" frames of at most 300 UTF-8 bytes each, never splitting a character, and stops
// after 64 frames.
it("splits Android text into whole-character frames of at most 300 UTF-8 bytes and stops after 64", async () => {
  const sent: string[] = [];
  let sockets = 0;
  class FakeInputWebSocket {
    static readonly OPEN = 1;
    readyState = 1;
    binaryType = "arraybuffer";
    onopen: (() => void) | null = null;
    onmessage: ((e: MessageEvent) => void) | null = null;
    onclose: ((e: CloseEvent) => void) | null = null;
    onerror: (() => void) | null = null;
    constructor(_url: string) {
      sockets += 1;
      queueMicrotask(() => this.onopen?.());
    }
    send(data: Uint8Array | ArrayBuffer | string) {
      if (typeof data === "string") sent.push(data);
    }
    close() {}
  }
  globalThis.WebSocket = FakeInputWebSocket as unknown as typeof WebSocket;
  // Android streams over WebCodecs; a decoder that is never fed is enough for the client to open its socket.
  globalThis.VideoDecoder = class { state = "unconfigured"; configure() {} decode() {} close() {} } as unknown as typeof VideoDecoder;
  globalThis.EncodedVideoChunk = class {} as unknown as typeof EncodedVideoChunk;
  // The transport probe answers plain WebSocket streaming, so the client opens its Android socket.
  globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({ stream: { transport: "ws" } }), { status: 200 })) as typeof fetch;
  const client = createDeviceStreamClient(
    {
      platform: "android",
      deviceId: "EMU-TEXT",
      access: { httpBase: "http://127.0.0.1:49202/api/device-hub", wsBase: "ws://127.0.0.1:49202/api/device-hub", query: {}, credentials: false },
    },
    { present: () => true },
    {
      onStatus: () => {},
      onScreen: () => {},
      onUnauthorized: () => {},
      onMjpegFallback: () => {},
      onInputConnected: () => {},
    },
  );
  try {
    client.start();
    // Android input needs only an open socket (no admission handshake as on iOS).
    await vi.waitFor(() => expect(sockets).toBeGreaterThan(0));
    await Promise.resolve();
    const texts = () => sent.map((frame) => JSON.parse(frame) as { type: string; text?: string }).filter((frame) => frame.type === "text").map((frame) => frame.text);

    client.sendText("a".repeat(299) + "한" + "😀".repeat(3));
    expect(texts()).toEqual(["a".repeat(299), "한" + "😀".repeat(3)]);

    sent.length = 0;
    client.sendText("b".repeat(300 * 70));
    expect(texts()).toEqual(Array.from({ length: 64 }, () => "b".repeat(300)));
  } finally {
    client.stop();
  }
});

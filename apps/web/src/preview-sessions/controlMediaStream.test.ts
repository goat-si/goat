import { describe, expect, it, vi } from "vitest";
import {
  CONTROL_MEDIA_CLOSE_REVOKED,
  CONTROL_MEDIA_FLAG_KEYFRAME,
  CONTROL_MEDIA_FLAG_PRIVATE_WIPE,
  CONTROL_MEDIA_HEADER_BYTES,
  CONTROL_MEDIA_PROTOCOL_VERSION,
  type ControlMediaCodec,
  type ControlMediaSurface,
} from "@goat2/client/control-media-envelope";
import { createControlMediaStreamClient } from "./controlMediaStream.ts";

const SURFACE_CODE: Record<ControlMediaSurface, number> = { desktop: 0, browser: 1, phone: 2 };
const CODEC_CODE: Record<ControlMediaCodec, number> = { jpeg: 0, png: 1, webp: 2, signal: 3 };

function encodeControlMediaFrame(input: {
  surface: ControlMediaSurface;
  codec: ControlMediaCodec;
  flags: number;
  seq: number;
  width: number;
  height: number;
  timestampDeltaMs: number;
  cadenceStage: number;
  payload?: Uint8Array;
}): Uint8Array {
  const payload = input.payload ?? new Uint8Array(0);
  const out = new Uint8Array(CONTROL_MEDIA_HEADER_BYTES + payload.byteLength);
  const view = new DataView(out.buffer);
  view.setUint8(0, CONTROL_MEDIA_PROTOCOL_VERSION);
  view.setUint8(1, SURFACE_CODE[input.surface]);
  view.setUint8(2, CODEC_CODE[input.codec]);
  view.setUint8(3, input.flags);
  view.setUint32(4, input.seq >>> 0, false);
  view.setUint16(8, input.width & 0xffff, false);
  view.setUint16(10, input.height & 0xffff, false);
  view.setUint32(12, input.timestampDeltaMs >>> 0, false);
  view.setUint8(16, input.cadenceStage & 0xff);
  if (payload.byteLength > 0) out.set(payload, CONTROL_MEDIA_HEADER_BYTES);
  return out;
}

class FakeWebSocket {
  static instances: FakeWebSocket[] = [];
  readonly url: string;
  binaryType = "blob";
  readyState = 0;
  sent: string[] = [];
  private listeners = new Map<string, Array<(event: any) => void>>();

  constructor(url: string) {
    this.url = url;
    FakeWebSocket.instances.push(this);
  }

  addEventListener(type: string, fn: (event: any) => void) {
    const list = this.listeners.get(type) ?? [];
    list.push(fn);
    this.listeners.set(type, list);
  }

  send(data: string) {
    this.sent.push(data);
  }

  close() {
    this.readyState = 3;
  }

  emit(type: string, event: any) {
    if (type === "open") this.readyState = 1;
    if (type === "close") this.readyState = 3;
    for (const fn of this.listeners.get(type) ?? []) fn(event);
  }
}

describe("createControlMediaStreamClient", () => {
  it("parses 17-byte binary frames, refreshes ticket on pre-open 401/1006, and wipes+stops on 4401", async () => {
    FakeWebSocket.instances = [];
    let mintCalls = 0;
    const fetchFn = vi.fn(async () => {
      mintCalls += 1;
      return new Response(
        JSON.stringify({
          ticket: `ticket-${mintCalls}`,
          sessionId: `cms_${mintCalls}`,
          expiresInSecs: 30,
          expiresAtMs: 999999,
          wsPath: "/ws/control/media",
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }) as unknown as typeof fetch;

    const scheduled: Array<() => void> = [];
    const onFrame = vi.fn();
    const onPrivateWipe = vi.fn();
    const onUnavailable = vi.fn();
    const onViewport = vi.fn();
    const onRevoked = vi.fn();

    const client = createControlMediaStreamClient(
      {
        httpBase: "http://127.0.0.1:4123",
        token: "tok",
        surface: "desktop",
        threadId: "thr_1",
      },
      { onFrame, onPrivateWipe, onUnavailable, onViewport, onRevoked },
      {
        fetchFn,
        WebSocketCtor: FakeWebSocket as unknown as typeof WebSocket,
        scheduleRetry: (fn) => {
          scheduled.push(fn);
          return () => {};
        },
      },
    );

    await vi.waitFor(() => expect(FakeWebSocket.instances.length).toBe(1));
    const ws1 = FakeWebSocket.instances[0];
    expect(ws1?.url).toContain("ws://127.0.0.1:4123/ws/control/media");
    expect(ws1?.url).toContain("ticket=ticket-1");

    // Pre-open 1006 (HTTP 401 upgrade rejection) triggers bounded ticket refresh.
    ws1?.emit("close", { code: 1006, reason: "" });
    expect(scheduled.length).toBe(1);
    scheduled.shift()?.();
    await vi.waitFor(() => expect(FakeWebSocket.instances.length).toBe(2));
    const ws2 = FakeWebSocket.instances[1];
    expect(ws2?.url).toContain("ticket=ticket-2");

    ws2?.emit("open", {});
    ws2?.emit("message", {
      data: JSON.stringify({ type: "viewport", viewportWidth: 1440, viewportHeight: 900 }),
    });
    expect(onViewport).toHaveBeenCalledWith(1440, 900);

    const frameBuf = encodeControlMediaFrame({
      surface: "desktop",
      codec: "jpeg",
      flags: CONTROL_MEDIA_FLAG_KEYFRAME,
      seq: 7,
      width: 800,
      height: 600,
      timestampDeltaMs: 120,
      cadenceStage: 0,
      payload: new Uint8Array([0xff, 0xd8, 0xff, 0xd9]),
    });
    ws2?.emit("message", { data: frameBuf.buffer });
    expect(onFrame).toHaveBeenCalledTimes(1);
    expect(onFrame.mock.calls[0]?.[0]?.seq).toBe(7);
    expect(onFrame.mock.calls[0]?.[1]).toBe("image/jpeg");

    // Non-private unavailable signal (`paused`, `windowGone`) replaces live frame cleanly.
    ws2?.emit("message", {
      data: JSON.stringify({ type: "unavailable", reason: "paused", seq: 8 }),
    });
    expect(onUnavailable).toHaveBeenCalledWith("paused");

    // Takeover command sends JSON over the dedicated control media WS.
    expect(client.takeControl("req_1")).toBe(true);
    expect(JSON.parse(ws2?.sent[0] ?? "{}")).toMatchObject({
      type: "takeControl",
      surface: "desktop",
      reqId: "req_1",
    });

    // Private wipe signal invokes onPrivateWipe without calling onFrame.
    const wipeBuf = encodeControlMediaFrame({
      surface: "desktop",
      codec: "signal",
      flags: CONTROL_MEDIA_FLAG_PRIVATE_WIPE,
      seq: 8,
      width: 0,
      height: 0,
      timestampDeltaMs: 0,
      cadenceStage: 0,
    });
    ws2?.emit("message", { data: wipeBuf.buffer });
    expect(onPrivateWipe).toHaveBeenCalledTimes(1);

    // Forced close 4401 immediately wipes, invokes onRevoked, and does NOT schedule reconnect.
    ws2?.emit("close", { code: CONTROL_MEDIA_CLOSE_REVOKED, reason: "session_revoked" });
    expect(onPrivateWipe).toHaveBeenCalledTimes(2);
    expect(onRevoked).toHaveBeenCalledWith("session_revoked");
    expect(scheduled.length).toBe(0);
    expect(client.sessionId()).toBeNull();
  });
});

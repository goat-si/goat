import { describe, expect, it, vi } from "vite-plus/test";
import type {
  GoatPenSocketEventMap,
  GoatPenSocketEventName,
  GoatPenSocketNativeModule,
} from "./GoatPenSocketModule";

const expoMock = vi.hoisted(() => ({
  module: null as GoatPenSocketNativeModule | null,
}));

vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) =>
    name === "GoatPenSocket" ? expoMock.module : null,
}));

import { isNativePenRelaySocketAvailable } from "./GoatPenSocketModule";
import { createNativePenRelaySocketFactory, type PenRelaySocketEvent } from "./relaySocketFactory";

interface RecordedCall {
  readonly method: "connect" | "sendBinary" | "sendText" | "close";
  readonly args: ReadonlyArray<unknown>;
}

function createMockNativeModule() {
  const listeners = new Map<GoatPenSocketEventName, (payload: never) => void>();
  const calls: Array<RecordedCall> = [];
  const buffered = new Map<number, number>();
  const pendingSends = new Map<number, Array<number>>();

  const emit = <K extends GoatPenSocketEventName>(event: K, payload: GoatPenSocketEventMap[K]) => {
    const listener = listeners.get(event) as ((p: GoatPenSocketEventMap[K]) => void) | undefined;
    listener?.(payload);
  };

  const completeOneSend = (id: number) => {
    const queue = pendingSends.get(id);
    const size = queue?.shift();
    if (size === undefined) return;
    buffered.set(id, Math.max(0, (buffered.get(id) ?? 0) - size));
  };

  const module: GoatPenSocketNativeModule = {
    connect(id, url) {
      calls.push({ method: "connect", args: [id, url] });
      buffered.set(id, 0);
      pendingSends.set(id, []);
    },
    sendBinary(id, bytes) {
      calls.push({ method: "sendBinary", args: [id, bytes] });
      buffered.set(id, (buffered.get(id) ?? 0) + bytes.byteLength);
      pendingSends.get(id)?.push(bytes.byteLength);
    },
    sendText(id, text) {
      calls.push({ method: "sendText", args: [id, text] });
      const byteLength = new TextEncoder().encode(text).byteLength;
      buffered.set(id, (buffered.get(id) ?? 0) + byteLength);
      pendingSends.get(id)?.push(byteLength);
    },
    bufferedAmount(id) {
      return buffered.get(id) ?? 0;
    },
    close(id, code, reason) {
      calls.push({ method: "close", args: [id, code, reason] });
    },
    addListener(eventName, listener) {
      listeners.set(eventName, listener as (payload: never) => void);
      return {
        remove() {
          listeners.delete(eventName);
        },
      };
    },
  };

  return {
    module,
    calls,
    emit,
    completeOneSend,
    lastId: () => calls.findLast((call) => call.method === "connect")?.args[0] as number,
  };
}

describe("createNativePenRelaySocketFactory", () => {
  it("reports availability and throws when no native module is available", () => {
    expoMock.module = null;
    expect(isNativePenRelaySocketAvailable()).toBe(false);
    expect(() => createNativePenRelaySocketFactory()).toThrow(
      "GoatPenSocket native module is not available",
    );
    expect(() => createNativePenRelaySocketFactory(null)).toThrow(
      "GoatPenSocket native module is not available",
    );

    const mock = createMockNativeModule();
    expoMock.module = mock.module;
    try {
      expect(isNativePenRelaySocketAvailable()).toBe(true);
      const factory = createNativePenRelaySocketFactory();
      const socket = factory(
        "wss://pen-relay.pos090001.workers.dev/v1/client/aaaaaaaaaaaaaaaaaaaaaaaaaa",
      );
      expect(mock.calls).toEqual([
        {
          method: "connect",
          args: [1, "wss://pen-relay.pos090001.workers.dev/v1/client/aaaaaaaaaaaaaaaaaaaaaaaaaa"],
        },
      ]);
      expect(socket.readyState).toBe(0);
    } finally {
      expoMock.module = null;
    }
  });

  it("handles binary and text framing across both addEventListener and DOM on* handlers", () => {
    const mock = createMockNativeModule();
    const factory = createNativePenRelaySocketFactory(mock.module);
    const socket = factory(
      "wss://pen-relay.pos090001.workers.dev/v1/client/aaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    const id = mock.lastId();

    expect(socket.readyState).toBe(0);
    expect(socket.binaryType).toBe("arraybuffer");
    expect(socket.extensions).toBe("");

    const openEvents: Array<PenRelaySocketEvent> = [];
    const listenerMessages: Array<unknown> = [];
    const onMessageEvents: Array<unknown> = [];

    socket.onopen = (event) => openEvents.push(event);
    socket.onmessage = (event) => onMessageEvents.push(event.data);
    socket.addEventListener("message", (event) => listenerMessages.push(event.data));

    mock.emit("open", { id, extensions: "" });
    expect(socket.readyState).toBe(1);
    expect(openEvents).toEqual([{ type: "open" }]);

    // Send a sliced Uint8Array subarray to verify tight packing before passing to native.
    const backing = new Uint8Array([0xff, 0x01, 0x02, 0x03, 0xee]);
    const slice = backing.subarray(1, 4);
    socket.send(slice);
    socket.send("ping");

    const sentBinary = mock.calls.find((call) => call.method === "sendBinary")
      ?.args[1] as Uint8Array;
    expect(Array.from(sentBinary)).toEqual([0x01, 0x02, 0x03]);
    expect(sentBinary.byteOffset).toBe(0);
    expect(sentBinary.buffer.byteLength).toBe(3);
    expect(mock.calls.find((call) => call.method === "sendText")?.args).toEqual([id, "ping"]);

    // Receive native Uint8Array binary frame, base64-encoded binary fallback, and text pong.
    mock.emit("message", { id, data: new Uint8Array([10, 20, 30]), binary: true });
    mock.emit("message", { id, data: btoa("\x04\x05"), binary: true });
    mock.emit("message", { id, data: "pong", binary: false });

    expect(listenerMessages).toHaveLength(3);
    expect(onMessageEvents).toHaveLength(3);
    expect(Array.from(listenerMessages[0] as Uint8Array)).toEqual([10, 20, 30]);
    expect(Array.from(listenerMessages[1] as Uint8Array)).toEqual([4, 5]);
    expect(listenerMessages[2]).toBe("pong");
  });

  it("tracks synchronous bufferedAmount across sends and completions and resets to 0 on close", () => {
    const mock = createMockNativeModule();
    const factory = createNativePenRelaySocketFactory(mock.module);
    const socket = factory("wss://158-180-76-7.sslip.io/v1/client/aaaaaaaaaaaaaaaaaaaaaaaaaa");
    const id = mock.lastId();

    expect(socket.bufferedAmount).toBe(0);
    mock.emit("open", { id });

    socket.send(new Uint8Array(1024));
    expect(socket.bufferedAmount).toBe(1024);

    socket.send("a:65536");
    expect(socket.bufferedAmount).toBe(1024 + 7);

    mock.completeOneSend(id);
    expect(socket.bufferedAmount).toBe(7);

    mock.completeOneSend(id);
    expect(socket.bufferedAmount).toBe(0);

    socket.send(new Uint8Array(512));
    expect(socket.bufferedAmount).toBe(512);

    mock.emit("close", { id, code: 4408, reason: "slow" });
    expect(socket.bufferedAmount).toBe(0);
  });

  it("forwards custom Pen close codes (4401, 4408) and passes null when aborting without a code", () => {
    const mock = createMockNativeModule();
    const factory = createNativePenRelaySocketFactory(mock.module);

    const first = factory(
      "wss://pen-relay.pos090001.workers.dev/v1/client/aaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    const firstId = mock.lastId();
    mock.emit("open", { id: firstId });

    const firstClosed = vi.fn();
    first.onclose = firstClosed;
    first.close(4408, "backpressure");
    expect(first.readyState).toBe(2);
    // Repeated close is a no-op.
    first.close(4400, "ignored");
    expect(mock.calls.filter((call) => call.method === "close")).toEqual([
      { method: "close", args: [firstId, 4408, "backpressure"] },
    ]);

    mock.emit("close", { id: firstId, code: 4408, reason: "backpressure" });
    expect(first.readyState).toBe(3);
    expect(firstClosed).toHaveBeenCalledTimes(1);
    expect(firstClosed).toHaveBeenCalledWith({
      type: "close",
      code: 4408,
      reason: "backpressure",
    });

    const second = factory(
      "wss://pen-relay.pos090001.workers.dev/v1/client/bbbbbbbbbbbbbbbbbbbbbbbbbb",
    );
    const secondId = mock.lastId();
    const secondClosed = vi.fn();
    second.addEventListener("close", secondClosed);
    mock.emit("open", { id: secondId });
    mock.emit("close", { id: secondId, code: 4401, reason: "unauthorized" });
    expect(secondClosed).toHaveBeenCalledWith({
      type: "close",
      code: 4401,
      reason: "unauthorized",
    });

    const third = factory(
      "wss://pen-relay.pos090001.workers.dev/v1/client/cccccccccccccccccccccccccc",
    );
    const thirdId = mock.lastId();
    third.close();
    expect(mock.calls.at(-1)).toEqual({ method: "close", args: [thirdId, null, ""] });
  });

  it("refuses sends before open or after close and drops late native events after close/error", () => {
    const mock = createMockNativeModule();
    const factory = createNativePenRelaySocketFactory(mock.module);
    const socket = factory(
      "wss://pen-relay.pos090001.workers.dev/v1/client/aaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    const id = mock.lastId();

    expect(() => socket.send("early")).toThrow("INVALID_STATE_ERR");

    const errors: Array<PenRelaySocketEvent> = [];
    const closes: Array<PenRelaySocketEvent> = [];
    const messages: Array<PenRelaySocketEvent> = [];
    socket.addEventListener("error", (event) => errors.push(event));
    socket.addEventListener("close", (event) => closes.push(event));
    socket.addEventListener("message", (event) => messages.push(event));

    mock.emit("error", { id, message: "connection refused" });
    mock.emit("close", { id, code: 1006, reason: "connection refused" });

    // Late events after close are ignored.
    mock.emit("open", { id });
    mock.emit("message", { id, data: "late", binary: false });
    mock.emit("error", { id, message: "late error" });
    mock.emit("close", { id, code: 1000, reason: "late close" });

    expect(socket.readyState).toBe(3);
    expect(errors).toEqual([{ type: "error", message: "connection refused" }]);
    expect(closes).toEqual([{ type: "close", code: 1006, reason: "connection refused" }]);
    expect(messages).toEqual([]);
    expect(() => socket.send("after-close")).toThrow("WebSocket is not open");
  });

  it("ignores a late open after close() while connecting and supports removeEventListener", () => {
    const mock = createMockNativeModule();
    const factory = createNativePenRelaySocketFactory(mock.module);
    const socket = factory(
      "wss://pen-relay.pos090001.workers.dev/v1/client/aaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    const id = mock.lastId();

    const opened = vi.fn();
    const removed = vi.fn();
    socket.addEventListener("open", opened);
    socket.addEventListener("close", removed);
    socket.removeEventListener("close", removed);

    socket.close(1000, "abandoned");
    mock.emit("open", { id });
    mock.emit("close", { id, code: 1000, reason: "abandoned" });

    expect(opened).not.toHaveBeenCalled();
    expect(removed).not.toHaveBeenCalled();
    expect(socket.readyState).toBe(3);
  });

  it("delivers batched messages frames in order and stops mid-batch if closed", () => {
    const mock = createMockNativeModule();
    const factory = createNativePenRelaySocketFactory(mock.module);
    const socket = factory(
      "wss://pen-relay.pos090001.workers.dev/v1/client/aaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    const id = mock.lastId();
    mock.emit("open", { id });

    const received: Array<unknown> = [];
    socket.addEventListener("message", (event) => {
      received.push(event.data);
      if (event.data === "stop-here") {
        socket.close(1000, "done");
      }
    });

    mock.emit("messages", {
      id,
      frames: [
        { data: new Uint8Array([1, 2]), binary: true },
        { data: "stop-here", binary: false },
        { data: "must-not-arrive", binary: false },
      ],
    });

    expect(received).toHaveLength(2);
    expect(Array.from(received[0] as Uint8Array)).toEqual([1, 2]);
    expect(received[1]).toBe("stop-here");
    expect(socket.readyState).toBe(2);
  });
});

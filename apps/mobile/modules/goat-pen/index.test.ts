import { describe, expect, it, vi } from "vite-plus/test";

const mock = vi.hoisted(() => ({
  newIdentity: vi.fn().mockResolvedValue({ noiseKey: "A".repeat(43), noisePub: "A".repeat(43) }), openSocket: vi.fn().mockResolvedValue("socket"), pair: vi.fn().mockResolvedValue({}), noisePubFromKey: vi.fn(), sendText: vi.fn().mockResolvedValue(undefined), closeSocket: vi.fn().mockResolvedValue(undefined), cancelOpen: vi.fn().mockResolvedValue(undefined),
  fetchToSink: vi.fn().mockResolvedValue({ status: 200, headers: { "content-type": "application/octet-stream" }, contentType: "application/octet-stream", bytesWritten: 42 }),
  upload: vi.fn().mockResolvedValue({ status: 200, headers: { "content-type": "application/json" }, contentType: "application/json", body: "{\"ok\":true}" }),
  allowedRelays: vi.fn().mockResolvedValue(["wss://relay.example"]),
  listeners: new Map<string, (event: unknown) => void>(),
}));
vi.mock("expo", () => ({ requireNativeModule: () => ({
  ...mock,
  addListener: (name: string, listener: (event: unknown) => void) => { mock.listeners.set(name, listener); return { remove() { mock.listeners.delete(name); } }; },
}) }));
import {
  BACKPRESSURE_CHUNK_BYTES,
  MAX_ACTIVE_SOCKETS,
  MAX_PAIRING_SOCKETS,
  MAX_QUEUED_CHARS,
  activePairingSocketCount,
  activeSocketCount,
  allowedRelays,
  cancelOpen,
  closeSocket,
  closedSocketHistorySize,
  fetchToSink,
  getSocketBackpressure,
  isMachineSocketCapEnforced,
  newIdentity,
  noisePubFromKey,
  onSocketClose,
  onSocketMessage,
  openSocket,
  pair,
  sendText,
  setEnforceMachineSocketCap,
  upload,
} from "./index";
const options = { noiseKey: "A".repeat(43), nodeId: "node", noisePub: "A".repeat(43), relays: ["wss://relay"], service: "goat2", path: "/ws", timeoutMs: 1000, requestId: "r1" };
describe("Pen native wrapper", () => {
  it("returns the compiled native relay allowlist", async () => {
    await expect(allowedRelays()).resolves.toEqual(["wss://relay.example"]);
    expect(mock.allowedRelays).toHaveBeenCalled();
  });
  it("returns the native Noise identity and derives public keys", async () => {
    mock.noisePubFromKey.mockResolvedValueOnce("pub");
    await expect(newIdentity()).resolves.toEqual({ noiseKey: "A".repeat(43), noisePub: "A".repeat(43) });
    await expect(noisePubFromKey("A".repeat(43))).resolves.toBe("pub");
    expect(mock.noisePubFromKey).toHaveBeenCalledWith("A".repeat(43));
  });
  it("checks canonical base64url keys and invite length", () => {
    expect(() => noisePubFromKey("bad=" )).toThrow();
    expect(() => noisePubFromKey("A".repeat(42) + "B")).toThrow();
    expect(() => pair({ ...options, inviteSecret: "x" })).toThrow();
    expect(() => pair({ ...options, inviteSecret: "A".repeat(43) })).not.toThrow();
  });
  it("checks relays and timeout bounds", async () => {
    expect(() => openSocket({ ...options, relays: [] })).toThrow();
    expect(() => openSocket({ ...options, relays: ["a\nb"] })).toThrow();
    for (const timeoutMs of [0, 120001, 1.5]) expect(() => openSocket({ ...options, timeoutMs })).toThrow();
    const id = await openSocket(options);
    await closeSocket(id, 1000, "");
  });
  it("rejects duplicate in-flight request ids across opens and permits reuse after settlement", async () => {
    let resolve!: (value: string) => void;
    mock.openSocket.mockReturnValueOnce(new Promise<string>((done) => { resolve = done; }));
    const pending = openSocket(options);
    expect(() => pair({ ...options, inviteSecret: "A".repeat(43) })).toThrow(/requestId/);
    await cancelOpen(options.requestId);
    expect(mock.cancelOpen).toHaveBeenCalledWith(options.requestId);
    resolve("socket"); const first = await pending;
    await closeSocket(first, 1000, "");
    mock.openSocket.mockResolvedValueOnce("again");
    const second = await openSocket(options);
    expect(second).toBe("again");
    await closeSocket(second, 1000, "");
    expect(() => openSocket({ ...options, requestId: "" })).toThrow(/requestId/);
  });
  it("enforces MAX_ACTIVE_SOCKETS = 2 when hybrid socket cap is enabled while granting pairing an independent slot", async () => {
    expect(MAX_ACTIVE_SOCKETS).toBe(2);
    expect(MAX_PAIRING_SOCKETS).toBe(1);
    expect(isMachineSocketCapEnforced()).toBe(false);
    setEnforceMachineSocketCap(true);
    try {
      mock.openSocket
        .mockResolvedValueOnce("sock-1")
        .mockResolvedValueOnce("sock-2")
        .mockResolvedValueOnce("pair-1")
        .mockResolvedValueOnce("sock-3");
      const s1 = await openSocket({ ...options, requestId: "cap-1" });
      const s2 = await openSocket({ ...options, requestId: "cap-2" });
      expect(activeSocketCount()).toBe(2);
      expect(() => openSocket({ ...options, requestId: "cap-3" })).toThrow(RangeError);

      // Pairing uses its own independent slot and succeeds even with 2 active machine sockets.
      const p1 = await openSocket({ ...options, requestId: "pair-req-1", purpose: "pairing" });
      expect(p1).toBe("pair-1");
      expect(activeSocketCount()).toBe(2);
      expect(activePairingSocketCount()).toBe(1);
      expect(() => openSocket({ ...options, requestId: "pair-req-2", purpose: "pairing" })).toThrow(RangeError);
      await closeSocket(p1, 1000, "");
      expect(activePairingSocketCount()).toBe(0);

      await closeSocket(s2, 1000, "");
      expect(activeSocketCount()).toBe(1);
      const s3 = await openSocket({ ...options, requestId: "cap-3" });
      expect(s3).toBe("sock-3");
      expect(activeSocketCount()).toBe(2);
      await closeSocket(s1, 1000, "");
      await closeSocket(s3, 1000, "");
      expect(activeSocketCount()).toBe(0);
    } finally {
      setEnforceMachineSocketCap(false);
    }
  });
  it("allows 3+ machine sockets when hybrid socket cap switch is off by default", async () => {
    expect(isMachineSocketCapEnforced()).toBe(false);
    mock.openSocket
      .mockResolvedValueOnce("multi-1")
      .mockResolvedValueOnce("multi-2")
      .mockResolvedValueOnce("multi-3");
    const s1 = await openSocket({ ...options, requestId: "multi-req-1" });
    const s2 = await openSocket({ ...options, requestId: "multi-req-2" });
    const s3 = await openSocket({ ...options, requestId: "multi-req-3" });
    expect(activeSocketCount()).toBe(3);
    await closeSocket(s1, 1000, "");
    await closeSocket(s2, 1000, "");
    await closeSocket(s3, 1000, "");
    expect(activeSocketCount()).toBe(0);
  });
  it("counts UTF-8 bytes (not UTF-16 code units) for the 8 MiB sendText and receive queue caps", async () => {
    // 3-byte UTF-8 character '한' x (MAX_QUEUED_CHARS / 2) is 12 MiB UTF-8 despite 4M chars < 8M.
    const multibyte = "한".repeat(Math.floor(MAX_QUEUED_CHARS / 2));
    await expect(sendText("utf8-out", multibyte)).rejects.toThrow(RangeError);

    const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({ socketId: "utf8-in", text: multibyte });
    const sub = onSocketClose("utf8-in", close);
    await Promise.resolve();
    await Promise.resolve();
    expect(mock.closeSocket).toHaveBeenCalledWith("utf8-in", 1009, "receive queue exceeded");
    expect(close).toHaveBeenCalledTimes(1);
    sub.remove();
  });
  it("closes and reports overflow once at 8 MiB maxQueuedChars, even when the native close follows", async () => {
    expect(MAX_QUEUED_CHARS).toBe(8 * 1024 * 1024);
    expect(BACKPRESSURE_CHUNK_BYTES).toBe(64 * 1024);
    const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({socketId: "overflow", text: "x".repeat(MAX_QUEUED_CHARS + 1)});
    const subscription = onSocketClose("overflow", close);
    await Promise.resolve(); await Promise.resolve();
    expect(mock.closeSocket).toHaveBeenCalledWith("overflow", 1009, "receive queue exceeded");
    mock.listeners.get("onSocketClose")!({socketId: "overflow", code: 1009, reason: "receive queue exceeded", clean: true});
    expect(close).toHaveBeenCalledTimes(1);
    expect(close).toHaveBeenCalledWith(expect.objectContaining({clean: false, error: "socket message queue exceeded limit"}));
    subscription.remove();
  });
  it("applies 64 KiB outbound chunk backpressure and rejects writes exceeding 8 MiB", async () => {
    let releaseFirst!: () => void;
    mock.sendText.mockImplementationOnce(() => new Promise<void>((done) => { releaseFirst = done; }));
    const chunk = "a".repeat(BACKPRESSURE_CHUNK_BYTES);
    const first = sendText("bp-sock", chunk);
    expect(getSocketBackpressure("bp-sock")).toMatchObject({
      queuedChars: BACKPRESSURE_CHUNK_BYTES,
      highWaterChars: BACKPRESSURE_CHUNK_BYTES,
      maxQueuedChars: MAX_QUEUED_CHARS,
      pressured: true,
    });
    await expect(sendText("bp-sock", "b".repeat(MAX_QUEUED_CHARS))).rejects.toThrow(RangeError);
    releaseFirst();
    await first;
    expect(getSocketBackpressure("bp-sock").pressured).toBe(false);
  });
  it("routes messages by socket id and delivers one close per socket", () => {
    const message = vi.fn(); const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({socketId: "one", text: "early"});
    const a = onSocketMessage("one", message); const b = onSocketClose("one", close);
    mock.listeners.get("onSocketMessage")!({socketId: "two", text: "ignore"});
    mock.listeners.get("onSocketMessage")!({socketId: "one", text: "hello"});
    mock.listeners.get("onSocketClose")!({socketId: "two", code: 1000, reason: "", clean: true});
    mock.listeners.get("onSocketClose")!({socketId: "one", code: 1000, reason: "", clean: true});
    mock.listeners.get("onSocketClose")!({socketId: "one", code: 1006, reason: "", clean: false});
    mock.listeners.get("onSocketMessage")!({socketId: "one", text: "after close"});
    expect(message.mock.calls.map(([event]) => event.text)).toEqual(["early", "hello"]);
    expect(close).toHaveBeenCalledTimes(1); expect(close).toHaveBeenCalledWith(expect.objectContaining({code: 1000}));
    a.remove(); b.remove();
  });
  it("holds a close until the messages queued before it reach a listener", () => {
    const order: string[] = [];
    const b = onSocketClose("three", () => order.push("close"));
    mock.listeners.get("onSocketMessage")!({socketId: "three", text: "m1"});
    mock.listeners.get("onSocketMessage")!({socketId: "three", text: "m2"});
    mock.listeners.get("onSocketClose")!({socketId: "three", code: 1000, reason: "", clean: true});
    expect(order).toEqual([]);
    const a = onSocketMessage("three", (event) => order.push(event.text));
    expect(order).toEqual(["m1", "m2", "close"]);
    a.remove(); b.remove();
  });
  it("validates close codes and reasons like WebSocket.close", () => {
    for (const code of [999, 1001, 1005, 1006, 1015, 2999, 5000, 1000.5]) expect(() => closeSocket("s", code, "")).toThrow(RangeError);
    expect(() => closeSocket("s", 1000, "é".repeat(62))).toThrow(RangeError);
    expect(() => closeSocket("s", 4000, "é".repeat(61) + "a")).not.toThrow();
    expect(() => closeSocket("s", 3000, "")).not.toThrow();
  });
  it("validates fetchToSink options and forwards sanitized requests to native", async () => {
    const fetchResult = await fetchToSink({
      ...options,
      requestId: "fetch-1",
      path: "/api/assets/tok/photo.png?v=1",
      sinkPath: "/cache/photo.png",
      headers: { Accept: "image/png" },
      maxBytes: 1024 * 1024,
    });
    expect(fetchResult).toEqual({
      status: 200,
      headers: { "content-type": "application/octet-stream" },
      contentType: "application/octet-stream",
      bytesWritten: 42,
    });
    expect(mock.fetchToSink).toHaveBeenCalledWith(
      expect.objectContaining({
        method: "GET",
        path: "/api/assets/tok/photo.png?v=1",
        sinkPath: "/cache/photo.png",
        headers: { Accept: "image/png" },
        maxBytes: 1024 * 1024,
      }),
    );

    expect(() => fetchToSink({ ...options, requestId: "f-bad-1", path: "//evil/x", sinkPath: "/tmp/a" })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-2", path: "/ok\r\nX: 1", sinkPath: "/tmp/a" })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-3", path: "/ok", sinkPath: "" })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-4", path: "/ok", sinkPath: "/tmp/a", maxBytes: 0 })).toThrow(RangeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-5", path: "/ok", sinkPath: "/tmp/a", headers: { Host: "spoof" } })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-5b", path: "/ok", sinkPath: "/tmp/a", headers: { Origin: "https://evil.example" } })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-5c", path: "/ok", sinkPath: "/tmp/a", headers: { Cookie: "sid=1" } })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-6", path: "/ok", sinkPath: "/tmp/a", headers: { "X-Ok": "a\nb" } })).toThrow(TypeError);
  });
  it("validates upload options, rejects conflicting payload sources, and tracks in-flight requestId", async () => {
    const uploadResult = await upload({
      ...options,
      requestId: "upload-1",
      method: "POST",
      path: "/api/attachments/upload",
      sourcePath: "/cache/file.pdf",
      headers: { "Content-Type": "application/pdf" },
    });
    expect(uploadResult.status).toBe(200);
    expect(mock.upload).toHaveBeenCalledWith(
      expect.objectContaining({
        method: "POST",
        path: "/api/attachments/upload",
        sourcePath: "/cache/file.pdf",
        headers: { "Content-Type": "application/pdf" },
      }),
    );

    expect(() => upload({ ...options, requestId: "u-bad-1", path: "relative", bodyText: "hi" })).toThrow(TypeError);
    expect(() => upload({ ...options, requestId: "u-bad-2", path: "/ok", sourcePath: "/a", bodyText: "hi" })).toThrow(TypeError);
    expect(() => upload({ ...options, requestId: "u-bad-3", path: "/ok", sourcePath: "/a\0b" })).toThrow(TypeError);
    expect(() => upload({ ...options, requestId: "u-bad-4", path: "/ok", headers: { "Transfer-Encoding": "chunked" }, bodyText: "hi" })).toThrow(TypeError);
    expect(() => upload({ ...options, requestId: "u-bad-5", path: "/ok", headers: { "Bad Name": "v" }, bodyText: "hi" })).toThrow(TypeError);

    let resolveUpload!: (value: { status: number; headers: Record<string, string>; contentType: string; body: string }) => void;
    mock.upload.mockReturnValueOnce(new Promise((done) => { resolveUpload = done; }));
    const inFlightUpload = upload({ ...options, requestId: "dup-http", path: "/api/voice/transcribe", bodyText: "{}" });
    expect(() => fetchToSink({ ...options, requestId: "dup-http", path: "/api/assets/1", sinkPath: "/tmp/a" })).toThrow(/requestId/);
    resolveUpload({ status: 200, headers: {}, contentType: "application/json", body: "{}" });
    await inFlightUpload;
  });

  it("preserves strict FIFO sendText ordering when frames arrive while an initial small fast-path send is still in flight", async () => {
    const started: string[] = [];
    const completed: string[] = [];
    const releases = new Map<string, () => void>();
    mock.sendText.mockImplementation((_id: string, text: string) => {
      started.push(text);
      return new Promise<void>((resolve) => {
        releases.set(text, () => {
          completed.push(text);
          resolve();
        });
      });
    });
    try {
      const p1 = sendText("fifo-sock", "frame-1");
      const p2 = sendText("fifo-sock", "frame-2");
      const p3 = sendText("fifo-sock", "frame-3");

      // Flush microtasks: frame-2 and frame-3 must NOT overtake frame-1 while frame-1 is still in flight.
      await Promise.resolve();
      await Promise.resolve();
      expect(started).toEqual(["frame-1"]);

      releases.get("frame-1")!();
      await p1;
      await Promise.resolve();
      expect(started).toEqual(["frame-1", "frame-2"]);

      releases.get("frame-2")!();
      await p2;
      await Promise.resolve();
      expect(started).toEqual(["frame-1", "frame-2", "frame-3"]);

      releases.get("frame-3")!();
      await p3;
      expect(completed).toEqual(["frame-1", "frame-2", "frame-3"]);
      expect(getSocketBackpressure("fifo-sock").queuedChars).toBe(0);
    } finally {
      mock.sendText.mockReset().mockResolvedValue(undefined);
    }
  });

  it("delivers batched onSocketMessages frames in order and stops mid-batch if socket closes", () => {
    const received: string[] = [];
    const sub = onSocketMessage("batch-sock", (event) => {
      received.push(event.text);
      if (event.text === "stop") {
        mock.listeners.get("onSocketClose")!({
          socketId: "batch-sock",
          code: 1000,
          reason: "done",
          clean: true,
        });
      }
    });
    mock.listeners.get("onSocketMessages")!({
      socketId: "batch-sock",
      texts: ["f1", "stop", "after-close"],
    });
    expect(received).toEqual(["f1", "stop"]);
    sub.remove();
  });

  it("bounds closed socket history size so long-lived sessions never leak memory", () => {
    for (let i = 0; i < 320; i++) {
      mock.listeners.get("onSocketClose")!({
        socketId: `bounded-close-${i}`,
        code: 1000,
        reason: "",
        clean: true,
      });
    }
    expect(closedSocketHistorySize()).toBeLessThanOrEqual(256);
  });
});

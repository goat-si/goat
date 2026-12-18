import { describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  openSocket: vi.fn(), cancelOpen: vi.fn(async () => {}), sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}), onSocketMessage: vi.fn(), onSocketClose: vi.fn(),
  onTransportActivity: vi.fn((_id: string, _listener: (event: { socketId: string }) => void) => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
  offerSchemaBinary: vi.fn(async () => {}), sendSchemaBinary: vi.fn(async () => {}),
}));
// The socket double as the Rust transport adapter (mobile Pen L3-A: every Pen socket runs on Rust).
vi.mock("./penTransportBridge", () => ({
  resolveRustPenAdapter: async () => ({ ...native, compiledRelays: () => ["wss://relay.example"] }),
}));
import { PenSocket } from "./penSocket";
import {
  CLOSE_TOO_BIG,
  STREAM_CONTROL,
  STREAM_VT_DELTA,
  S2AckTracker,
  SCHEMA_BINARY_MAX_WIRE_BYTES,
  decodeSchemaBinary,
  encodeSchemaBinary,
  encodeSchemaBinaryAck,
} from "./schemaBinaryCodec";
import {
  CLIENT_WS_ZSTD_CAP,
  CLIENT_WS_ZSTD_DICT_CAP,
  decodeClientWsZstdFrame,
  localOffer,
  looksLikeClientWsZstd,
  readGrant,
} from "./transportNegotiation";

async function openSocket() {
  const messages: Array<(event: { socketId: string; text: string }) => void> = [];
  native.openSocket.mockReset().mockImplementation(async () => "socket");
  for (const fn of [native.sendText, native.closeSocket, native.offerSchemaBinary, native.sendSchemaBinary]) fn.mockClear();
  native.onSocketMessage.mockImplementation((_id, callback) => { messages.push(callback); return { remove() {} }; });
  native.onSocketClose.mockImplementation(() => ({ remove() {} }));
  const socket = new PenSocket({ nodeId: "node", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
  const received: unknown[] = [];
  socket.addEventListener("message", (event) => received.push((event as { data: unknown }).data));
  await vi.waitFor(() => expect(socket.readyState).toBe(1));
  await vi.waitFor(() => expect(native.offerSchemaBinary).toHaveBeenCalledOnce());
  const reqId = (native.offerSchemaBinary.mock.calls[0] as unknown as [string, string])[1];
  const deliver = (text: string) => { for (const m of messages) m({ socketId: "socket", text }); };
  return { socket, received, reqId, deliver };
}

const grant = (reqId: string, granted: string[]) => JSON.stringify({ type: "transport_negotiated", reqId, granted });

describe("PenSocket SchemaBinary (Part 9 P9-1)", () => {
  it("refuses a binary frame with 1003 before the host granted the codec", async () => {
    const t = await openSocket();
    expect(t.socket.schemaBinaryGranted()).toBe(false);
    t.socket.send(encodeSchemaBinary(STREAM_CONTROL, 0, "{}"));
    expect(native.sendSchemaBinary).not.toHaveBeenCalled();
    expect(native.sendText).not.toHaveBeenCalled();
    expect(native.closeSocket).toHaveBeenCalledWith("socket", 1003, "binary frames need transport negotiation");
  });

  it("negotiates, hides the grant from listeners and sends the frame's text as binary", async () => {
    const t = await openSocket();
    t.deliver(grant(t.reqId, ["codec/schema-binary-v1", "flow/credit-window-v1"]));
    expect(t.socket.schemaBinaryGranted()).toBe(true);
    expect(t.received).toEqual([]);
    t.socket.send(encodeSchemaBinary(STREAM_CONTROL, 0, '{"type":"ping"}'));
    expect(native.sendSchemaBinary).toHaveBeenCalledWith("socket", '{"type":"ping"}');
    t.deliver('{"type":"pong"}');
    expect(t.received).toEqual(['{"type":"pong"}']);
    // Plain bytes stay on the text path.
    t.socket.send(new TextEncoder().encode("plain"));
    expect(native.sendText).toHaveBeenLastCalledWith("socket", "plain");
  });

  it("keeps text when the grant is partial or goes beyond the offer", async () => {
    for (const granted of [["codec/schema-binary-v1"], ["codec/schema-binary-v1", "flow/credit-window-v1", "codec/zstd-v1"]]) {
      const t = await openSocket();
      t.deliver(grant(t.reqId, granted));
      expect(t.socket.schemaBinaryGranted()).toBe(false);
      t.socket.send(encodeSchemaBinary(STREAM_CONTROL, 0, "{}"));
      expect(native.closeSocket).toHaveBeenCalledWith("socket", 1003, expect.any(String));
    }
  });

  it("refuses a granted frame whose header is over the cap", async () => {
    const t = await openSocket();
    t.deliver(grant(t.reqId, ["codec/schema-binary-v1", "flow/credit-window-v1"]));
    const frame = encodeSchemaBinary(STREAM_CONTROL, 0, "{}");
    new DataView(frame.buffer).setUint32(12, 9 * 1024 * 1024);
    t.socket.send(frame);
    expect(native.sendSchemaBinary).not.toHaveBeenCalled();
    expect(native.closeSocket).toHaveBeenCalledWith("socket", CLOSE_TOO_BIG, "frame over the 8 MiB cap");
  });
});

describe("schema-binary codec and negotiation", () => {
  it("round-trips, checks the header first and refuses zstd", () => {
    const bytes = encodeSchemaBinary(STREAM_VT_DELTA, 7, '{"t":"안녕"}', { idempotent: true });
    expect(decodeSchemaBinary(bytes)).toEqual({ ok: true, frame: { stream: 2, seq: 7, idempotent: true, text: '{"t":"안녕"}' } });
    expect(decodeSchemaBinary(encodeSchemaBinaryAck(STREAM_VT_DELTA, 3))).toEqual({ ok: true, frame: { stream: 2, seq: 3, idempotent: false, text: undefined } });
    const zstd = encodeSchemaBinary(STREAM_CONTROL, 0, "{}");
    zstd[5] = 0x01;
    expect(decodeSchemaBinary(zstd)).toMatchObject({ ok: false, closeCode: 1003 });
    expect(decodeSchemaBinary(new Uint8Array([0x47, 0x53, 0x42, 0x31]))).toMatchObject({ ok: false, closeCode: 1002 });
    const bad = encodeSchemaBinary(STREAM_CONTROL, 0, "ab");
    bad[20] = 0xff;
    expect(decodeSchemaBinary(bad)).toMatchObject({ ok: false, closeCode: 1007 });
  });

  it("acknowledges S2 every four frames and refuses gaps", () => {
    // A whole frame is one 8 MiB message.
    expect(encodeSchemaBinary(STREAM_CONTROL, 0, "x".repeat(SCHEMA_BINARY_MAX_WIRE_BYTES)).length).toBe(8 * 1024 * 1024);
    expect(() => encodeSchemaBinary(STREAM_CONTROL, 0, "x".repeat(SCHEMA_BINARY_MAX_WIRE_BYTES + 1))).toThrow("8 MiB");
    const tracker = new S2AckTracker();
    expect([0, 1, 2, 3, 4, 5, 6, 7].map((seq) => tracker.onFrame(seq, 10))).toEqual([null, null, null, 3, null, null, null, 7]);
    expect(() => tracker.onFrame(9, 10)).toThrow("out of order");
  });

  it("offers nothing without the native binary calls and reads only its own grant", () => {
    expect(localOffer({ sendText() {} })).toEqual([]);
    const offer = localOffer(native);
    expect(offer).toEqual(["codec/schema-binary-v1", "flow/credit-window-v1"]);
    expect(readGrant('{"type":"pong"}', offer, "r")).toEqual({ kind: "not-a-grant" });
    expect(readGrant(grant("other", offer as string[]), offer, "r")).toEqual({ kind: "not-a-grant" });
    expect(readGrant(JSON.stringify({ type: "transport_negotiated", reqId: "r", granted: [], error: "already_negotiated" }), offer, "r")).toEqual({ kind: "refused", reason: "already_negotiated" });
    expect(readGrant(grant("r", []), offer, "r")).toEqual({
      kind: "granted",
      tokens: [],
      binary: false,
      zstd: "off",
      dictMismatch: false,
    });
  });

  it("negotiates client_ws.zstd/1 with pinned dict, raw fallback, and fail-closed dict mismatch", () => {
    const zstdOnly = localOffer({ sendText() {} }, { clientWsZstd: true });
    expect(zstdOnly).toEqual([CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP]);

    expect(readGrant(grant("r", [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP]), zstdOnly, "r")).toEqual({
      kind: "granted",
      tokens: [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP],
      binary: false,
      zstd: "dict",
      dictMismatch: false,
    });

    expect(readGrant(grant("r", [CLIENT_WS_ZSTD_CAP]), zstdOnly, "r")).toEqual({
      kind: "granted",
      tokens: [CLIENT_WS_ZSTD_CAP],
      binary: false,
      zstd: "raw",
      dictMismatch: false,
    });

    // Unrecognized dict hash or host dictMismatch flag falls back cleanly to uncompressed JSON.
    expect(readGrant(grant("r", [CLIENT_WS_ZSTD_CAP, "dict:deadbeef00000000"]), zstdOnly, "r")).toEqual({
      kind: "granted",
      tokens: [CLIENT_WS_ZSTD_CAP, "dict:deadbeef00000000"],
      binary: false,
      zstd: "off",
      dictMismatch: true,
    });
    expect(
      readGrant(
        JSON.stringify({ type: "transport_negotiated", reqId: "r", granted: [], dictMismatch: true }),
        zstdOnly,
        "r",
      ),
    ).toEqual({
      kind: "granted",
      tokens: [],
      binary: false,
      zstd: "off",
      dictMismatch: true,
    });

    // Identity Z1 envelope round-trips when negotiated and is refused when off.
    const payload = new TextEncoder().encode('{"type":"ping"}');
    const z1 = new Uint8Array(8 + payload.length);
    z1.set([0x5a, 0x31, 0x00, 0x00, 0x00, 0x00, 0x00, payload.length]);
    z1.set(payload, 8);
    expect(looksLikeClientWsZstd(z1)).toBe(true);
    expect(decodeClientWsZstdFrame(z1, "off")).toEqual({ ok: false, reason: "not_negotiated" });
    expect(decodeClientWsZstdFrame(z1, "dict")).toEqual({ ok: true, text: '{"type":"ping"}' });
  });

  it("never offers client_ws.zstd/1 on a bridge without offerClientWsZstd and stays on plain JSON", async () => {
    native.openSocket.mockReset().mockImplementation(async () => "socket");
    for (const fn of [native.sendText, native.closeSocket, native.offerSchemaBinary, native.sendSchemaBinary]) fn.mockClear();
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation(() => ({ remove() {} }));
    const socket = new PenSocket({
      nodeId: "node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      clientWsZstd: true,
    });
    await vi.waitFor(() => expect(socket.readyState).toBe(1));
    // Bridge has SchemaBinary only (no offerClientWsZstd): zstd stays off and never triggers 1003.
    expect(socket.clientWsZstdMode()).toBe("off");
    expect(native.sendText).not.toHaveBeenCalled();
  });
});

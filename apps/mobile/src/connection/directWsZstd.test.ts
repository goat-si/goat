import { describe, expect, it, vi } from "vite-plus/test";
import { offerDirectWsZstd } from "./directWsZstd";
import { CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP, localOffer } from "./transportNegotiation";

const tokens = [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP];
const grant = (granted: readonly string[], reqId = "one") =>
  JSON.stringify({ type: "transport_negotiated", reqId, granted });

describe("direct WebSocket native Z1 ingress", () => {
  const native = {
    offerClientWsZstd: (reqId: string) => JSON.stringify({ type: "transport_negotiate", reqId, offer: tokens }),
    decodeClientWsZstd: vi.fn(() => '{"type":"pong"}'),
  };
  it.each(["raw", "dict"] as const)("applies a correlated %s grant before the very next frame", async (mode) => {
    const socket = { readyState: 1, send: vi.fn() };
    const codec = await offerDirectWsZstd(socket, tokens, "one", async () => native);
    expect(socket.send).toHaveBeenCalledWith(native.offerClientWsZstd("one"));
    const frame = Uint8Array.of(90, 49, 0, 0, 0, 0, 0, 2, 123, 125);
    expect(codec?.consumeGrant(grant(tokens, "other"))).toBe(false);
    expect(() => codec?.decode(frame)).toThrow(/not negotiated/);
    expect(codec?.consumeGrant(grant(mode === "raw" ? [tokens[0]!] : tokens))).toBe(true);
    expect(() => codec?.decode(new Uint8Array(8 * 1024 * 1024 + 9))).toThrow(/wire limit/);
    expect(codec?.decode(frame)).toBe('{"type":"pong"}');
    expect(native.decodeClientWsZstd).toHaveBeenLastCalledWith(frame, mode);
    expect(codec?.consumeGrant(grant([]))).toBe(false);
    socket.readyState = 3;
    expect(() => codec?.decode(frame)).toThrow(/not negotiated/);
  });

  it("keeps old hosts, missing native decoders, declined grants and Go Pen on JSON", async () => {
    const socket = { readyState: 1, send: vi.fn() };
    const load = vi.fn(async () => native);
    expect(await offerDirectWsZstd(socket, [], "one", load)).toBeNull();
    expect(await offerDirectWsZstd(socket, tokens, "x".repeat(129), load)).toBeNull();
    expect(load).not.toHaveBeenCalled();
    expect(await offerDirectWsZstd(socket, tokens, "one", async () => null)).toBeNull();
    expect(await offerDirectWsZstd(socket, tokens, "one", async () => ({}))).toBeNull();
    expect(socket.send).not.toHaveBeenCalled();
    expect(localOffer(native, { clientWsZstd: false })).toEqual([]);
    for (const granted of [[], [CLIENT_WS_ZSTD_CAP, "dict:deadbeef00000000"]]) {
      const codec = await offerDirectWsZstd(socket, tokens, "one", load);
      expect(codec?.consumeGrant(grant(granted))).toBe(true);
      expect(() => codec?.decode(new Uint8Array())).toThrow(/not negotiated/);
    }
  });
});

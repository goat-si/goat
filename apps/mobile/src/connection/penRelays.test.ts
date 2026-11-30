import { describe, expect, it, vi } from "vite-plus/test";
import { encodePairQr } from "../../../../packages/v1/pen-protocol/src/client/pairing";
import { decodeMobilePenPairQr, loadPenRelays, allowedPenRelays } from "./penRelays";

const native = vi.hoisted(() => ({ allowedRelays: vi.fn(async () => ["wss://relay.example"]) }));
vi.mock("@goat/mobile-pen-native", () => native);

const qr = encodePairQr({
  nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
  serverNoisePub: new Uint8Array(32).fill(1),
  secret: new Uint8Array(32).fill(2),
  expiresAt: 2_000,
  relays: ["wss://relay.example"],
});

describe("mobile Pen relay allowlist", () => {
  it("fails closed without a compiled list", () => {
    expect(() => decodeMobilePenPairQr(qr, { nowSeconds: 1_000 })).toThrow(
      "this build has no Pen relay list",
    );
  });

  it("accepts a listed relay and rejects an unlisted relay", () => {
    expect(decodeMobilePenPairQr(qr, { nowSeconds: 1_000, compiledRelays: ["https://relay.example"] }).relays)
      .toEqual(["wss://relay.example"]);
    expect(() => decodeMobilePenPairQr(qr, { nowSeconds: 1_000, compiledRelays: ["wss://other.example"] }))
      .toThrow("a relay is not one this app dials");
  });

  it("loads the native allowlist once and filters later offers", async () => {
    const compiled = await loadPenRelays();
    await loadPenRelays();
    expect(native.allowedRelays).toHaveBeenCalledOnce();
    expect(allowedPenRelays(compiled, ["wss://evil.example", "wss://relay.example"])).toEqual(["wss://relay.example"]);
    expect(() => allowedPenRelays(compiled, ["wss://evil.example"])).toThrow("no allowed Pen relays");
  });
});

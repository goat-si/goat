import { describe, expect, it, vi } from "vite-plus/test";
import { encodePairQr } from "../../../../packages/pen-protocol/src/client/pairing";
import {
  allowedPenRelays,
  decodeMobilePenPairQr,
  dialPenRelays,
  isPenPairingQrPayload,
  loadPenRelays,
  resetPenRelaysForTests,
} from "./penRelays";

const rust = vi.hoisted(() => ({
  adapter: null as null | { compiledRelays: () => readonly string[] | null },
  resolves: 0,
}));
vi.mock("./penTransportBridge", () => ({
  resolveRustPenAdapter: async () => {
    rust.resolves += 1;
    return rust.adapter;
  },
}));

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

  it("fails closed without the Rust transport or its relay export, and reads again on the next call (L3-A)", async () => {
    resetPenRelaysForTests();
    rust.adapter = null;
    await expect(loadPenRelays()).rejects.toMatchObject({ code: "ERR_PEN_RS_UNAVAILABLE" });
    rust.adapter = { compiledRelays: () => null };
    await expect(loadPenRelays()).rejects.toMatchObject({ code: "ERR_PEN_RS_UNAVAILABLE" });
    rust.adapter = { compiledRelays: () => { throw new Error("Rust Pen relay list is unusable"); } };
    await expect(loadPenRelays()).rejects.toThrow("unusable");
    resetPenRelaysForTests();
  });

  it("loads Rust's compiled allowlist once and filters later offers", async () => {
    resetPenRelaysForTests();
    rust.resolves = 0;
    rust.adapter = { compiledRelays: vi.fn(() => ["wss://relay.example"]) };
    const compiled = await loadPenRelays();
    await loadPenRelays();
    expect(rust.resolves).toBe(1);
    expect(allowedPenRelays(compiled, ["wss://evil.example", "wss://relay.example"])).toEqual(["wss://relay.example"]);
    expect(() => allowedPenRelays(compiled, ["wss://evil.example"])).toThrow("no allowed Pen relays");
    // a machine paired from a version 2 QR may have no relay this app dials, only direct addresses
    expect(allowedPenRelays(compiled, ["wss://evil.example"], ["100.101.1.2:47021"])).toEqual([]);
    expect(allowedPenRelays(compiled, [], ["100.101.1.2:47021"])).toEqual([]);
    expect(() => allowedPenRelays(compiled, [], [])).toThrow("no allowed Pen relays");
  });

  it("hands Go each allowed relay spelled as the compiled list spells it, so Go's relay cache dedupes it", () => {
    // Go's list (pen/internal/relays) is https; a pairing QR and the saved target keep the wss origin.
    const compiled = ["https://primary.example", "https://fallback.example"];
    expect(dialPenRelays(compiled, ["wss://fallback.example", "wss://primary.example", "https://primary.example/"])).toEqual([
      "https://fallback.example",
      "https://primary.example",
    ]);
    expect(dialPenRelays(compiled, ["wss://other.example"], ["192.168.1.20:47021"])).toEqual([]);
    expect(() => dialPenRelays(compiled, ["wss://other.example"])).toThrow("no allowed Pen relays");
    // The saved form stays the wss origin.
    expect(allowedPenRelays(compiled, ["https://primary.example"])).toEqual(["wss://primary.example"]);
  });
});

describe("isPenPairingQrPayload", () => {
  it.each([
    "goat2://pair?pen=abc123_DEF-456",
    "goat2-dev://pair?pen=payload_01-AZ",
    "goat2-preview://pair?pen=XYZ789",
    "  goat2://pair?pen=trimmedPayload_1-2 \n",
    "goat://pair?pen=abc123_DEF-456",
    "goat-dev://pair?pen=payload_01-AZ",
    "goat-preview://pair?pen=XYZ789",
    "  goat://pair?pen=trimmedLegacyPayload_1-2 \n",
  ])("accepts valid Pen pairing QR link: %s", (input) => {
    expect(isPenPairingQrPayload(input)).toBe(true);
  });

  it.each([
    "",
    "   ",
    "goat2://pair?pairingUrl=https://192.168.1.10:3773#token=abc",
    "goat://pair?pairingUrl=https://192.168.1.10:3773#token=abc",
    "https://192.168.1.10:3773/pair#token=abc",
    "http://100.82.53.91:3773",
    "t3code://pair?pen=abc123",
    "goat2://pair?pen=",
    "goat://pair?pen=",
    "goat2://pair?pen=abc+def=",
    "goat://pair?pen=abc+def=",
    "goat2://pair?pen=abc123&extra=1",
    "goat://pair?pen=abc123&extra=1",
    "goat2://other?pen=abc123",
    "goat://other?pen=abc123",
    "goat2-beta://pair?pen=abc123",
    "goat-beta://pair?pen=abc123",
  ])("rejects non-Pen or malformed payload: %s", (input) => {
    expect(isPenPairingQrPayload(input)).toBe(false);
  });
});

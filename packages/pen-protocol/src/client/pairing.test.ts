// @effect-diagnostics nodeBuiltinImport:off - node:crypto is the independent reference for the derivations.
import * as NodeCrypto from "node:crypto";
import { APP_SCHEMES } from "@goat2/client/mobile-app-identity";
import { describe, expect, it } from "vite-plus/test";
import service from "../../vectors/service.json" with { type: "json" };
import pair from "../../vectors/servicepair.json" with { type: "json" };
import { fromBase64Url, fromHex, toBase64Url, toHex } from "./bytes.ts";
import { x25519PublicKey } from "./crypto.ts";
import {
  encodePayloadLine,
  Kind,
  MESSAGE2_PAYLOAD_TEXT,
  prologue,
  startInitiator,
} from "./noise.ts";
import {
  DEFAULT_PEN_RELAYS,
  decodePairQr,
  encodePairQr,
  filterRelays,
  LEGACY_PAIR_LINK_SCHEMES,
  PAIR_LINK_SCHEMES,
  pairingCode,
  pairingSas,
  type PairQrFields,
  serviceInviteId,
  servicePairPayload,
  servicePayload,
  servicePsk,
} from "./pairing.ts";

const RELAY_A = "https://pen-relay.pos090001.workers.dev";
const RELAY_B = "https://158-180-76-7.sslip.io";
const compiledRelays = [RELAY_A, RELAY_B, "wss://a"];
const now = 1_800_000_000;
const fields: PairQrFields = {
  nodeId: "cc5gqlek2e2rhfy6rnliqgvlrm",
  serverNoisePub: fromHex("0f".repeat(32)),
  secret: fromHex("55".repeat(32)),
  expiresAt: now + 300,
  relays: [RELAY_A, RELAY_B],
};
const options = { compiledRelays, nowSeconds: now };
const link = (bytes: Uint8Array, scheme = "goat2") => scheme + "://pair?pen=" + toBase64Url(bytes);
const refusal = (input: string | Uint8Array, opts = options) => {
  try {
    decodePairQr(input, opts);
  } catch (error) {
    return (error as { code?: string }).code;
  }
  return "accepted";
};
// Hand-built payloads for layout rules the encoder would never produce.
function layout(parts: {
  version?: number;
  relayCount?: number;
  relays?: ReadonlyArray<Uint8Array>;
  trailing?: Uint8Array;
  serverKey?: Uint8Array;
  expiresAt?: number;
}) {
  const head = new Uint8Array(86);
  head[0] = parts.version ?? 1;
  head.set(fromHex("10ba7ee5642e15893c6a6c4e2c8fa6ad").subarray(0, 16), 1);
  head.set(parts.serverKey ?? fields.serverNoisePub, 17);
  head.set(fields.secret, 49);
  new DataView(head.buffer).setUint32(81, parts.expiresAt ?? fields.expiresAt);
  const relays = parts.relays ?? [new TextEncoder().encode("wss://a")];
  head[85] = parts.relayCount ?? relays.length;
  const chunks: Array<number> = [...head];
  for (const relay of relays) chunks.push(relay.length, ...relay);
  chunks.push(...(parts.trailing ?? []));
  return Uint8Array.from(chunks);
}
const url = (text: string) => new TextEncoder().encode(text);

describe("pairing QR (design 9.1, 9.3)", () => {
  it("round trips one and two relays at the smallest reachable valid size (94 bytes) and at 216 bytes", () => {
    const smallest = encodePairQr({ ...fields, relays: ["wss://a"] });
    expect(smallest.length).toBe(94);
    expect(decodePairQr(link(smallest), options)).toMatchObject({
      nodeId: fields.nodeId,
      relays: ["wss://a"],
      expiresAt: fields.expiresAt,
    });
    const long = (label: string) => "https://" + label + "x".repeat(53 - label.length) + ".io";
    const largest = encodePairQr({ ...fields, relays: [long("a"), long("b")] });
    expect(largest.length).toBe(216);
    const decoded = decodePairQr(largest, {
      ...options,
      compiledRelays: [long("a"), long("b")],
    });
    expect(decoded.relays).toEqual(
      [long("a"), long("b")].map((u) => u.replace("https://", "wss://")),
    );
    expect(toHex(decoded.secret)).toBe(toHex(fields.secret));
    expect(toHex(decoded.serverNoisePub)).toBe(toHex(fields.serverNoisePub));
  });

  it("normalizes https and wss relay URLs to one wss origin and keeps the release relays", () => {
    expect(DEFAULT_PEN_RELAYS).toEqual([
      "wss://158-180-76-7.sslip.io",
      "wss://goat2-pen-relay.pos090001.workers.dev",
      "wss://pen-relay.pos090001.workers.dev",
    ]);
    const decoded = decodePairQr(link(encodePairQr(fields)), options);
    expect(decoded.relays).toEqual([
      "wss://pen-relay.pos090001.workers.dev",
      "wss://158-180-76-7.sslip.io",
    ]);
    expect(
      decodePairQr(
        encodePairQr({
          ...fields,
          relays: ["https://158-180-76-7.sslip.io", "https://goat2-pen-relay.pos090001.workers.dev"],
        }),
        { ...options, compiledRelays: DEFAULT_PEN_RELAYS },
      ).relays,
    ).toEqual([
      "wss://158-180-76-7.sslip.io",
      "wss://goat2-pen-relay.pos090001.workers.dev",
    ]);
    expect(
      decodePairQr(
        encodePairQr({ ...fields, relays: ["WSS://Pen-Relay.POS090001.workers.dev:443/"] }),
        options,
      ).relays,
    ).toEqual(["wss://pen-relay.pos090001.workers.dev"]);
  });

  it.each([
    ["version 0", layout({ version: 0 }), "qr/version"],
    ["version 3", layout({ version: 3 }), "qr/version"],
    ["87 bytes", layout({}).subarray(0, 87), "qr/length"],
    ["217 bytes of version 1", layout({ trailing: new Uint8Array(217 - 94) }), "qr/length"],
    ["a trailing byte", layout({ trailing: Uint8Array.of(0) }), "qr/trailing"],
    ["relay count 0", layout({ relayCount: 0 }), "qr/relay-count"],
    [
      "relay count 3",
      layout({ relays: [url("wss://a"), url("wss://b"), url("wss://c")] }),
      "qr/relay-count",
    ],
    [
      "a zero-length relay",
      layout({ relays: [new Uint8Array(0)], trailing: new Uint8Array(8) }),
      "qr/relay-length",
    ],
    ["a 65-byte relay", layout({ relays: [url("wss://" + "a".repeat(59))] }), "qr/relay-length"],
    ["scheme http", layout({ relays: [url("http://a")] }), "qr/relay-url"],
    ["scheme ws", layout({ relays: [url("ws://a")] }), "qr/relay-url"],
    ["port 8443", layout({ relays: [url("wss://a:8443")] }), "qr/relay-url"],
    ["a path", layout({ relays: [url("wss://a/v1")] }), "qr/relay-url"],
    ["a query", layout({ relays: [url("wss://a?x=1")] }), "qr/relay-url"],
    ["userinfo", layout({ relays: [url("wss://u@a")] }), "qr/relay-url"],
    ["a fragment", layout({ relays: [url("wss://a#f")] }), "qr/relay-url"],
    [
      "a duplicate origin",
      layout({ relays: [url("wss://a"), url("https://a:443")] }),
      "qr/relay-duplicate",
    ],
    [
      "an origin off the compiled list",
      layout({ relays: [url("wss://a"), url("wss://evil")] }),
      "qr/relay-not-allowed",
    ],
    ["an all-zero server key", layout({ serverKey: new Uint8Array(32) }), "qr/server-key"],
    ["an expiry more than 60 s past", layout({ expiresAt: now - 61 }), "qr/expired"],
  ])("refuses %s", (_name, payload, code) => {
    expect(refusal(payload)).toBe(code);
  });

  it("accepts an expiry up to 60 s in the past (clock skew; the daemon enforces the real one)", () => {
    expect(refusal(layout({ expiresAt: now - 60 }))).toBe("accepted");
  });

  it("a link of the largest QR (288 payload characters) decodes; a longer or very long link is refused as too long", () => {
    const long = (label: string) => "https://" + label + "x".repeat(53 - label.length) + ".io";
    const largest = encodePairQr({ ...fields, relays: [long("a"), long("b")] });
    const largestLink = link(largest, "goat2-preview");
    expect(largestLink.length).toBe("goat2-preview://pair?pen=".length + 288);
    expect(
      decodePairQr(largestLink, { ...options, compiledRelays: [long("a"), long("b")] }).relays,
    ).toHaveLength(2);
    expect(refusal(link(Uint8Array.of(...largest, 0)))).toBe("qr/length");
    expect(refusal(link(Uint8Array.of(...largest, 0), "goat"))).toBe("qr/length");
    expect(refusal("goat2://pair?pen=" + "A".repeat(4_000_000))).toBe("qr/length");
    expect(refusal("goat://pair?pen=" + "A".repeat(4_000_000))).toBe("qr/length");
  });

  it.each([
    [
      "the GOAT 2 pairingUrl link of Tailscale pairing",
      "goat2://pair?pairingUrl=https%3A%2F%2Fhost",
    ],
    [
      "the legacy pairingUrl link of Tailscale pairing",
      "goat://pair?pairingUrl=https%3A%2F%2Fhost",
    ],
    ["both parameters", link(layout({})) + "&pairingUrl=x"],
    ["the legacy t3code scheme", link(layout({}), "t3code")],
    ["an unknown legacy channel suffix", link(layout({}), "goat-x")],
    ["an unknown GOAT 2 channel suffix", link(layout({}), "goat2-x")],
    ["padded base64url", link(layout({})) + "="],
    ["another host", link(layout({})).replace("://pair", "://pairing")],
  ])("is not a Pen QR: %s", (_name, text) => {
    expect(refusal(text)).toBe("qr/link");
  });

  it("accepts the app's own schemes and legacy GOAT 1 schemes", () => {
    expect([...PAIR_LINK_SCHEMES].sort()).toEqual([...APP_SCHEMES].sort());
    expect(PAIR_LINK_SCHEMES).toEqual(["goat2", "goat2-dev", "goat2-preview"]);
    expect(LEGACY_PAIR_LINK_SCHEMES).toEqual(["goat", "goat-dev", "goat-preview"]);
    for (const scheme of PAIR_LINK_SCHEMES)
      expect(refusal(link(layout({}), scheme))).toBe("accepted");
    for (const scheme of LEGACY_PAIR_LINK_SCHEMES)
      expect(refusal(link(layout({}), scheme))).toBe("accepted");
  });

  it("a relay list sent later is filtered to the compiled list; an empty result keeps the current list", () => {
    const current = ["wss://pen-relay.pos090001.workers.dev"];
    expect(filterRelays(compiledRelays, ["wss://evil", RELAY_B], current)).toEqual([
      "wss://158-180-76-7.sslip.io",
    ]);
    expect(filterRelays(compiledRelays, ["wss://evil"], current)).toEqual(current);
  });
});

// Shared with crates/goat2-mesh/src/pen/invite_tests.rs: the host writes these bytes, this phone reads them.
const SHARED = {
  nodeId: "cc5gqlek2e2rhfy6rnliqgvlrm",
  serverNoisePub: fromHex("07".repeat(32)),
  secret: fromHex("5a".repeat(32)),
  expiresAt: 0x01020304,
  relays: ["wss://relay.example"],
};
const SHARED_DIRECT = ["100.101.1.2:47021", "[fd7a:115c:a1e0::9]:47021", "192.168.1.20:47021"];
const V1_VECTOR = "0110ba682c8ad13513971e8b56881aab8b07070707070707070707070707070707070707070707070707070707070707075a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a0102030401137773733a2f2f72656c61792e6578616d706c65";
const V2_VECTOR = "0210ba682c8ad13513971e8b56881aab8b07070707070707070707070707070707070707070707070707070707070707075a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a0102030401137773733a2f2f72656c61792e6578616d706c65030464650102b7ad06fd7a115ca1e000000000000000000009b7ad04c0a80114b7ad";
const V2_NO_RELAY_VECTOR = "0210ba682c8ad13513971e8b56881aab8b07070707070707070707070707070707070707070707070707070707070707075a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a0102030400010464650102b7ad";
const sharedOptions = { compiledRelays: ["wss://relay.example"], nowSeconds: 0 };
// A v2 payload with the shared head and a hand-built tail, for layout rules the encoder would never produce.
const v2With = (tail: ReadonlyArray<number>) =>
  Uint8Array.from([...fromHex(V2_NO_RELAY_VECTOR).subarray(0, 85), ...tail]);
const v4 = (a: number, b: number, c: number, d: number, port = 47021) => [
  4,
  a,
  b,
  c,
  d,
  port >> 8,
  port & 255,
];

describe("pairing QR version 2: direct addresses (CONTRACT v1.7 Pairing QR)", () => {
  it("decodes the shared v2 vector and the encoder writes it byte for byte", () => {
    const decoded = decodePairQr(link(fromHex(V2_VECTOR)), sharedOptions);
    expect(decoded.relays).toEqual(["wss://relay.example"]);
    expect(decoded.direct).toEqual(SHARED_DIRECT);
    expect(decoded.nodeId).toBe(SHARED.nodeId);
    expect(toHex(encodePairQr({ ...SHARED, direct: SHARED_DIRECT }))).toBe(V2_VECTOR);
  });

  it("a v2 QR with no relay names the machine by its direct addresses alone", () => {
    const decoded = decodePairQr(fromHex(V2_NO_RELAY_VECTOR), {
      ...sharedOptions,
      compiledRelays: [],
    });
    expect(decoded.relays).toEqual([]);
    expect(decoded.direct).toEqual(["100.101.1.2:47021"]);
    expect(toHex(encodePairQr({ ...SHARED, relays: [], direct: ["100.101.1.2:47021"] }))).toBe(
      V2_NO_RELAY_VECTOR,
    );
  });

  it("without a direct address the encoder writes version 1 byte for byte, the QR an older phone reads", () => {
    expect(toHex(encodePairQr(SHARED))).toBe(V1_VECTOR);
    expect(toHex(encodePairQr({ ...SHARED, direct: [] }))).toBe(V1_VECTOR);
    expect(decodePairQr(fromHex(V1_VECTOR), sharedOptions)).toMatchObject({
      relays: ["wss://relay.example"],
      direct: [],
    });
  });

  it("keeps the order the host chose and writes IPv6 in its canonical text", () => {
    const decoded = decodePairQr(
      v2With([0, 2, 6, 0xfd, 0, ...new Array<number>(13).fill(0), 1, 0, 80, ...v4(10, 0, 0, 1, 1)]),
      { ...sharedOptions, compiledRelays: [] },
    );
    expect(decoded.direct).toEqual(["[fd00::1]:80", "10.0.0.1:1"]);
  });

  it.each([
    ["version 3", Uint8Array.from([3, ...fromHex(V2_NO_RELAY_VECTOR).subarray(1)]), "qr/version"],
    // 87 bytes: under the smallest QR, so a QR always names a relay or an address
    ["no relay and no address", v2With([0, 0]), "qr/length"],
    [
      "five addresses",
      v2With([0, 5, ...[1, 2, 3, 4, 5].flatMap((i) => v4(10, 0, 0, i))]),
      "qr/direct-count",
    ],
    [
      "three relays",
      v2With([3, 7, ...url("wss://a"), 7, ...url("wss://b"), 7, ...url("wss://c"), 1, ...v4(10, 0, 0, 1)]),
      "qr/relay-count",
    ],
    ["an unknown family", v2With([0, 1, 5, 10, 0, 0, 1, 0, 1]), "qr/direct-family"],
    ["a public IPv4", v2With([0, 1, ...v4(8, 8, 8, 8)]), "qr/direct-address"],
    ["loopback", v2With([0, 1, ...v4(127, 0, 0, 1)]), "qr/direct-address"],
    ["100.128.0.1 (outside 100.64/10)", v2With([0, 1, ...v4(100, 128, 0, 1)]), "qr/direct-address"],
    [
      "link-local IPv6",
      v2With([0, 1, 6, 0xfe, 0x80, ...new Array<number>(13).fill(0), 1, 0, 80]),
      "qr/direct-address",
    ],
    [
      "IPv4-mapped IPv6",
      v2With([0, 1, 6, ...new Array<number>(10).fill(0), 0xff, 0xff, 10, 0, 0, 1, 0, 80]),
      "qr/direct-address",
    ],
    ["port 0", v2With([0, 1, ...v4(10, 0, 0, 1, 0)]), "qr/direct-port"],
    [
      "the same address twice",
      v2With([0, 2, ...v4(10, 0, 0, 1), ...v4(10, 0, 0, 1)]),
      "qr/direct-duplicate",
    ],
    ["an address cut short", v2With([0, 1, 4, 10, 0, 0]), "qr/length"],
    ["no address count", v2With([1, 7, ...url("wss://a")]), "qr/length"],
    ["a trailing byte", v2With([0, 1, ...v4(10, 0, 0, 1), 0]), "qr/trailing"],
    ["294 bytes", new Uint8Array(294).fill(2), "qr/length"],
    [
      "a relay off the compiled list",
      v2With([1, 7, ...url("wss://b"), 1, ...v4(10, 0, 0, 1)]),
      "qr/relay-not-allowed",
    ],
  ])("refuses a v2 QR with %s", (_name, payload, code) => {
    expect(refusal(payload, { compiledRelays: ["wss://a"], nowSeconds: 0 })).toBe(code);
  });

  it("the encoder refuses what the decoder would refuse", () => {
    const encode = (direct: ReadonlyArray<string>, relays = SHARED.relays) => {
      try {
        encodePairQr({ ...SHARED, relays, direct });
      } catch (error) {
        return (error as { code?: string }).code;
      }
      return "written";
    };
    expect(encode(["8.8.8.8:47021"])).toBe("qr/direct-address");
    expect(encode(["10.0.0.1:0"])).toBe("qr/direct-port");
    expect(encode(["10.0.0.1"])).toBe("qr/direct-address");
    expect(encode(["10.0.0.1:1", "10.0.0.1:1"])).toBe("qr/direct-duplicate");
    expect(
      encode(["10.0.0.1:1", "10.0.0.2:1", "10.0.0.3:1", "10.0.0.4:1", "10.0.0.5:1"]),
    ).toBe("qr/direct-count");
    expect(encode([], [])).toBe("qr/relay-count");
    expect(encode(["10.0.0.1:1"], [])).toBe("written");
    const encodeHead = (overrides: Partial<PairQrFields>) => {
      try {
        encodePairQr({ ...SHARED, direct: SHARED_DIRECT, ...overrides });
      } catch (error) {
        return (error as { code?: string }).code;
      }
      return "written";
    };
    expect(encodeHead({ serverNoisePub: new Uint8Array(32) })).toBe("qr/server-key");
    expect(encodeHead({ serverNoisePub: new Uint8Array(31).fill(7) })).toBe("qr/server-key");
    expect(encodeHead({ secret: new Uint8Array(31) })).toBe("qr/secret");
    expect(encodeHead({ relays: ["wss://-x"] })).toBe("qr/relay-url");
    expect(encodeHead({ relays: ["wss://a:8443"] })).toBe("qr/relay-url");
    expect(encodeHead({ relays: ["wss://" + "a".repeat(59)] })).toBe("qr/relay-length");
    expect(encodeHead({ relays: ["wss://a", "https://A:443"] })).toBe("qr/relay-duplicate");
    expect(encodeHead({ direct: [] , relays: ["wss://-x"] })).toBe("qr/relay-url");
  });
});

describe("pairing derivations (design 5.1) against node:crypto", () => {
  const secret = fields.secret;
  it('invite id is base64url of SHA-256("pen/1 service invite" || S)[0..12]', () => {
    const digest = NodeCrypto.createHash("sha256")
      .update("pen/1 service invite")
      .update(secret)
      .digest();
    expect(serviceInviteId(secret)).toBe(digest.subarray(0, 12).toString("base64url"));
    expect(serviceInviteId(secret)).toHaveLength(16);
  });

  it('psk is HKDF-SHA256(S, empty salt, "pen/1 service psk" || nodeId || serverNoisePub || name, 32)', () => {
    const info = Buffer.concat([
      Buffer.from("pen/1 service psk" + fields.nodeId),
      Buffer.from(fields.serverNoisePub),
      Buffer.from("goat"),
    ]);
    const expected = Buffer.from(NodeCrypto.hkdfSync("sha256", secret, Buffer.alloc(0), info, 32));
    expect(toHex(servicePsk(secret, fields.nodeId, fields.serverNoisePub, "goat"))).toBe(
      expected.toString("hex"),
    );
  });

  it('sas is SHA-256("goat-pair/1 sas" || h) and the code is its first 8 bytes as a big-endian u64 mod 10^6', () => {
    const h = fromHex("27c06c9f262b5b3332ee9a05d0cd0f32b5ec535643db53883fb561249381ad17");
    const sas = NodeCrypto.createHash("sha256").update("goat-pair/1 sas").update(h).digest();
    expect(toHex(pairingSas(h))).toBe(sas.toString("hex"));
    expect(pairingCode(sas)).toBe(
      (sas.readBigUInt64BE(0) % 1_000_000n).toString().padStart(6, "0"),
    );
  });

  it("the code keeps leading zeros and handles the largest u64", () => {
    const sas = new Uint8Array(32);
    sas.set(fromHex("00000000000003e8")); // 1000
    expect(pairingCode(sas)).toBe("001000");
    sas.set(fromHex("ffffffffffffffff"));
    expect(pairingCode(sas)).toBe(((2n ** 64n - 1n) % 1_000_000n).toString().padStart(6, "0"));
  });

  it("message 1 payloads follow Go's Payload member order (v, stream, invite, name)", () => {
    expect(JSON.stringify(servicePairPayload("goat", "PI77rMJo0ciLFOT_"))).toBe(
      '{"v":1,"stream":"service-pair","invite":"PI77rMJo0ciLFOT_","name":"goat"}',
    );
    expect(JSON.stringify(servicePayload("goat"))).toBe('{"v":1,"stream":"service","name":"goat"}');
  });
});

describe("service-pair against vectors/servicepair.json (CONTRACT v1.3 Service invites, generated by Go)", () => {
  const keyOf = (privHex: string) => {
    const privateKey = fromHex(privHex);
    return { privateKey, publicKey: x25519PublicKey(privateKey) };
  };
  const node = keyOf(pair.node.noisePriv);
  const phone = keyOf(pair.phone.noisePriv);
  const secret = fromHex(pair.secret);
  const transcript = pair.transcript;
  const initiate = () =>
    startInitiator({
      kind: Kind.Join,
      nodeId: pair.node.nodeId,
      remoteStatic: node.publicKey,
      localStatic: phone,
      payload: servicePairPayload(pair.name, serviceInviteId(secret)),
      psk: servicePsk(secret, pair.node.nodeId, node.publicKey, pair.name),
      random: () => fromHex(transcript.initiatorEphemeralPriv),
    });

  it("S gives the vector's invite id and psk for its node and name", () => {
    expect(toBase64Url(node.publicKey)).toBe(pair.node.noisePub);
    expect(toBase64Url(phone.publicKey)).toBe(pair.phone.noisePub);
    expect(serviceInviteId(secret)).toBe(pair.inviteId);
    expect(toHex(servicePsk(secret, pair.node.nodeId, node.publicKey, pair.name))).toBe(pair.psk);
    expect(transcript.psk).toBe(pair.psk);
  });

  it("this initiator writes the vector's message 1 byte for byte, kind 0x03 and the service-pair payload included", () => {
    expect(transcript.kind).toBe(Kind.Join);
    expect(toHex(prologue(pair.node.nodeId, Kind.Join))).toBe(transcript.prologue);
    expect(
      new TextDecoder().decode(
        encodePayloadLine(servicePairPayload(pair.name, serviceInviteId(secret))),
      ),
    ).toBe(transcript.payload1);
    expect(toHex(initiate().message1)).toBe(transcript.message1);
  });

  it("the vector's message 2 carries payload2, the one plaintext this client accepts, and gives its h, key confirmation and records", () => {
    // readMessage2 accepts only this plaintext, so the message 2 it verifies below carries exactly payload2.
    expect(MESSAGE2_PAYLOAD_TEXT).toBe(transcript.payload2);
    const keys = initiate().readMessage2(fromHex(transcript.message2));
    expect(toHex(keys.handshakeHash)).toBe(transcript.handshakeHash);
    expect(toHex(keys.send.seal(new Uint8Array(0)))).toBe(transcript.keyConfirmation);
    expect(
      toHex(keys.send.seal(new TextEncoder().encode(transcript.initiatorRecordPlaintext))),
    ).toBe(transcript.initiatorRecord);
    expect(new TextDecoder().decode(keys.recv.open(fromHex(transcript.responderRecord)))).toBe(
      transcript.responderRecordPlaintext,
    );
  });

  it("the code this phone shows for that handshake is the vector's, from the sas the node writes in the pairing line", () => {
    const sas = pairingSas(initiate().readMessage2(fromHex(transcript.message2)).handshakeHash);
    expect(toHex(sas)).toBe(pair.sas);
    expect(toBase64Url(sas)).toBe(pair.sasText);
    expect(pairingCode(sas)).toBe(pair.code);
    // GOAT's server reads the code from the identity line's sas text (service.json pairing form); it is the same.
    const fromLine = fromBase64Url(pair.sasText);
    expect(fromLine && pairingCode(fromLine)).toBe(pair.code);
  });

  it.each(pair.codes)("a sas starting $sasPrefix gives code $code", ({ sasPrefix, code }) => {
    const sas = new Uint8Array(32);
    sas.set(fromHex(sasPrefix));
    expect(pairingCode(sas)).toBe(code);
  });

  it("the pairing identity line in service.json carries what this phone contributes, in the encodings it uses", () => {
    // invite: the 16-character I this phone derives; noisePub: its canonical static key; sas: 43 base64url characters.
    expect(service.pairing.invite).toBe(serviceInviteId(secret));
    const pub = fromBase64Url(service.pairing.noisePub);
    expect(pub && toBase64Url(pub)).toBe(service.pairing.noisePub);
    expect(pub?.length).toBe(32);
    const sas = fromBase64Url(service.pairing.sas);
    expect(sas && toBase64Url(sas)).toBe(service.pairing.sas);
    expect(sas?.length).toBe(32);
  });
});

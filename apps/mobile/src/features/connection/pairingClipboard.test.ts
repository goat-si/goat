import { describe, expect, it } from "vite-plus/test";
import { buildMeshJoinQrUri, buildTempWebQrUri } from "@goat2/shared/qrApproval";
import { classifyPairingInput, penChannelForScheme, penChannelForVariant } from "./pairingClipboard";

const SAMPLE_PEN_TOKEN = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8w";

describe("penChannelForVariant & penChannelForScheme", () => {
  it("maps development to dev and production/preview to release", () => {
    expect(penChannelForVariant("development")).toBe("dev");
    expect(penChannelForVariant("production")).toBe("release");
    expect(penChannelForVariant("preview")).toBe("release");
    expect(penChannelForVariant(undefined)).toBeNull();
  });

  it("maps goat2-dev/goat-dev to dev and other accepted schemes to release", () => {
    expect(penChannelForScheme("goat2-dev")).toBe("dev");
    expect(penChannelForScheme("goat-dev")).toBe("dev");
    expect(penChannelForScheme("goat2")).toBe("release");
    expect(penChannelForScheme("goat2-preview")).toBe("release");
    expect(penChannelForScheme("goat")).toBe("release");
    expect(penChannelForScheme("goat-preview")).toBe("release");
    expect(penChannelForScheme("t3code")).toBeNull();
  });
});

describe("classifyPairingInput", () => {
  it("extracts bare, quoted, multiline-wrapped, and prose-embedded Pen links", () => {
    const bare = `goat2://pair?pen=${SAMPLE_PEN_TOKEN}`;
    expect(classifyPairingInput(bare, { currentChannel: "release" })).toEqual({
      kind: "pen-link",
      payload: bare,
      scheme: "goat2",
      channelMismatch: null,
    });

    const quotedAndWrapped = ` “goat2://pair?pen=${SAMPLE_PEN_TOKEN.slice(0, 20)}\n${SAMPLE_PEN_TOKEN.slice(20)}” `;
    expect(classifyPairingInput(quotedAndWrapped, { currentChannel: "release" })).toEqual({
      kind: "pen-link",
      payload: bare,
      scheme: "goat2",
      channelMismatch: null,
    });

    const inProse = `Pair my Mac with: goat2://pair?pen=${SAMPLE_PEN_TOKEN}. Thanks!`;
    expect(classifyPairingInput(inProse, { currentChannel: "release" })).toEqual({
      kind: "pen-link",
      payload: bare,
      scheme: "goat2",
      channelMismatch: null,
    });

    const extraQuery = `goat2://pair?pen=${SAMPLE_PEN_TOKEN}&utm_source=copy`;
    expect(classifyPairingInput(extraQuery, { currentChannel: "release" })).toEqual({
      kind: "pen-link",
      payload: bare,
      scheme: "goat2",
      channelMismatch: null,
    });
  });

  it("treats preview and legacy goat:// as release channel, and flags dev vs release mismatch", () => {
    const previewLink = `goat2-preview://pair?pen=${SAMPLE_PEN_TOKEN}`;
    expect(classifyPairingInput(previewLink, { currentChannel: "release" })).toMatchObject({
      kind: "pen-link",
      channelMismatch: null,
    });

    const legacyRelease = `goat://pair?pen=${SAMPLE_PEN_TOKEN}`;
    expect(classifyPairingInput(legacyRelease, { currentChannel: "release" })).toMatchObject({
      kind: "pen-link",
      channelMismatch: null,
    });

    const devLink = `goat2-dev://pair?pen=${SAMPLE_PEN_TOKEN}`;
    expect(classifyPairingInput(devLink, { currentChannel: "release" })).toEqual({
      kind: "pen-link",
      payload: devLink,
      scheme: "goat2-dev",
      channelMismatch: {
        expectedChannel: "release",
        scannedChannel: "dev",
        scannedScheme: "goat2-dev",
      },
    });

    expect(classifyPairingInput(`goat2://pair?pen=${SAMPLE_PEN_TOKEN}`, { currentChannel: "dev" })).toEqual({
      kind: "pen-link",
      payload: `goat2://pair?pen=${SAMPLE_PEN_TOKEN}`,
      scheme: "goat2",
      channelMismatch: {
        expectedChannel: "dev",
        scannedChannel: "release",
        scannedScheme: "goat2",
      },
    });
  });

  it("preserves GOAT 1 hub pairing links (pairingUrl, IPv6, Tailscale MagicDNS, hosted)", () => {
    const wrapped =
      "goat2://pair?pairingUrl=https%3A%2F%2Fhub.tail1234.ts.net%2Fpair%23token%3Dhub-secret";
    expect(classifyPairingInput(wrapped)).toEqual({
      kind: "hub-link",
      pairingUrl: "https://hub.tail1234.ts.net/pair#token=hub-secret",
      host: "https://hub.tail1234.ts.net",
      code: "hub-secret",
    });

    const t3Wrapped =
      "t3code://pair?pairingUrl=http%3A%2F%2F%5Bfd7a%3A115c%3Aa1e0%3A%3A9%5D%3A3773%2F%23token%3Dip6-tok";
    expect(classifyPairingInput(t3Wrapped)).toEqual({
      kind: "hub-link",
      pairingUrl: "http://[fd7a:115c:a1e0::9]:3773/#token=ip6-tok",
      host: "http://[fd7a:115c:a1e0::9]:3773",
      code: "ip6-tok",
    });

    const embeddedHub = "Open https://hub.tail1234.ts.net/#token=abc123 to pair";
    expect(classifyPairingInput(embeddedHub)).toEqual({
      kind: "hub-link",
      pairingUrl: "https://hub.tail1234.ts.net/#token=abc123",
      host: "https://hub.tail1234.ts.net",
      code: "abc123",
    });
  });

  it("detects bare 6-digit SAS codes only when the whole trimmed string is 6 digits", () => {
    expect(classifyPairingInput("482917")).toEqual({ kind: "sas-code", code: "482917" });
    expect(classifyPairingInput("  482 917  ")).toEqual({ kind: "sas-code", code: "482917" });
    expect(classifyPairingInput("code is 482917")).toEqual({
      kind: "unrecognized",
      reason: "not-goat-qr",
    });
  });

  it("rejects t3code://pair?pen=, empty goat2://pair, Wi-Fi QRs, and random URLs before dialing", () => {
    expect(classifyPairingInput("")).toEqual({ kind: "empty" });
    expect(classifyPairingInput(`t3code://pair?pen=${SAMPLE_PEN_TOKEN}`)).toEqual({
      kind: "unrecognized",
      reason: "not-goat-qr",
    });
    expect(classifyPairingInput("goat2://pair")).toEqual({
      kind: "unrecognized",
      reason: "missing-pen-param",
    });
    expect(classifyPairingInput("WIFI:S:HomeNet;T:WPA;P:secret;;")).toEqual({
      kind: "unrecognized",
      reason: "not-goat-qr",
    });
    expect(classifyPairingInput("https://example.com/welcome")).toEqual({
      kind: "unrecognized",
      reason: "non-pairing-url",
    });
  });

  it("classifies valid, expired, secret-laden, and spoofed approval QR codes", () => {
    const nowMs = 1_765_497_600_000;
    const hash43 = "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI";
    const meshUri = buildMeshJoinQrUri({
      joinChallenge: "abcdefghijklmnopqrstuv",
      newDevicePubKeyHash: hash43,
      targetMeshId: "mesh_1",
      approverNodeId: "node_approver_1",
      requestId: "req_1234567890ab",
      nowMs,
      ttlSec: 90,
    });
    expect(classifyPairingInput(meshUri, { nowMs })).toMatchObject({
      kind: "mesh-join-approve",
      payload: {
        kind: "mesh_join",
        joinChallenge: "abcdefghijklmnopqrstuv",
        newDevicePubKeyHash: hash43,
        targetMeshId: "mesh_1",
        approverNodeId: "node_approver_1",
        requestId: "req_1234567890ab",
      },
    });
    expect(classifyPairingInput(meshUri, { nowMs: nowMs + 91_000 })).toMatchObject({
      kind: "approve-qr-expired",
      target: "mesh",
    });

    const webUri = buildTempWebQrUri({
      qrSessionId: "sess_1234567890",
      nonce: "abcdefghijklmnopqrstuv",
      webPubKeyHash: hash43,
      origin: "https://app.trygoat.ai",
      nowMs,
      ttlSec: 60,
    });
    expect(classifyPairingInput(webUri, { nowMs })).toMatchObject({
      kind: "temp-web-approve",
      payload: {
        kind: "temp_web",
        qrSessionId: "sess_1234567890",
        nonce: "abcdefghijklmnopqrstuv",
        webPubKeyHash: hash43,
        origin: "https://app.trygoat.ai",
      },
    });
    expect(classifyPairingInput(webUri, { nowMs: nowMs + 61_000 })).toMatchObject({
      kind: "approve-qr-expired",
      target: "web",
    });

    // Reject secret-laden QRs, spoofed origins, and external deep-link approval URLs.
    expect(classifyPairingInput(`${meshUri}&verifyCode=123456`, { nowMs })).toMatchObject({
      kind: "approve-qr-invalid",
    });
    expect(classifyPairingInput(`${meshUri}&token=secret-jwt`, { nowMs })).toMatchObject({
      kind: "approve-qr-invalid",
    });
    expect(
      classifyPairingInput(
        `goat2-approve:web/v1?s=sess_1234567890&n=abcdefghijklmnopqrstuv&p=${hash43}&o=https%3A%2F%2Fapp.trygoat.ai.evil.com&e=${Math.floor(nowMs / 1000) + 60}`,
        { nowMs },
      ),
    ).toMatchObject({
      kind: "approve-qr-invalid",
    });
    expect(classifyPairingInput("goat2://approve?c=abc", { nowMs })).toMatchObject({
      kind: "approve-qr-invalid",
    });
  });
});

import { describe, expect, it } from "vite-plus/test";
import { PenPairingBusyError, PenPairingDecodeError } from "../../connection/penPairing";
import {
  formatNotPairedReason,
  formatPenChannelMismatch,
  formatPenPairingError,
  formatRejectedPairingInput,
} from "./pairingErrorCopy";

describe("pairingErrorCopy", () => {
  it("formats specific decode error codes without leaking secrets", () => {
    expect(formatPenPairingError(new PenPairingDecodeError("qr/expired"))).toContain("expired");
    expect(formatPenPairingError(new PenPairingDecodeError("qr/relay-not-allowed"))).toContain("relay");
    expect(formatPenPairingError(new PenPairingDecodeError("qr/version"))).toContain("newer version");
    expect(formatPenPairingError(new PenPairingDecodeError("qr/corrupt"))).toContain("damaged");
    expect(formatPenPairingError(new PenPairingBusyError())).toContain("already in progress");
  });

  it("formats channel mismatch clearly for dev vs release", () => {
    expect(
      formatPenChannelMismatch({
        expectedChannel: "release",
        scannedChannel: "dev",
        scannedScheme: "goat2-dev",
      }),
    ).toContain("GOAT 2 Dev");
    expect(
      formatPenChannelMismatch({
        expectedChannel: "dev",
        scannedChannel: "release",
        scannedScheme: "goat2",
      }),
    ).toContain("GOAT 2");
  });

  it("suggests iOS Local Network settings only for LAN failures on iOS, not Tailscale or Android", () => {
    const lanReason =
      "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again.";
    const tailnetReason =
      "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.";

    const iosLan = formatNotPairedReason(lanReason, { isIos: true });
    expect(iosLan.showLocalNetworkSettings).toBe(true);
    expect(iosLan.message).toContain("Local Network");

    const androidLan = formatNotPairedReason(lanReason, { isIos: false });
    expect(androidLan.showLocalNetworkSettings).toBe(false);

    const iosTailnet = formatNotPairedReason(tailnetReason, { isIos: true });
    expect(iosTailnet.showLocalNetworkSettings).toBe(false);
    expect(iosTailnet.message).toContain("Tailscale");

    const offline = formatNotPairedReason(lanReason, { isIos: true, isOffline: true });
    expect(offline.showLocalNetworkSettings).toBe(false);
    expect(offline.message).toContain("offline");
  });

  it("explains rejected clipboard/QR inputs cleanly", () => {
    expect(formatRejectedPairingInput({ kind: "empty" })).toContain("Clipboard is empty");
    expect(formatRejectedPairingInput({ kind: "sas-code", code: "123456" })).toContain("6-digit");
    expect(formatRejectedPairingInput({ kind: "unrecognized", reason: "not-goat-qr" })).toContain(
      "Not a GOAT pairing code",
    );
  });
});

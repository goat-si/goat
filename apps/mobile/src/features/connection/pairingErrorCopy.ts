import { PenPairingBusyError, PenPairingDecodeError } from "../../connection/penPairing";
import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";
import type { ClassifiedPairingInput, PenChannelMismatch } from "./pairingClipboard";

export function formatPenChannelMismatch(
  mismatch: PenChannelMismatch,
  gt: SafeGTFn = fallbackTranslate,
): string {
  if (mismatch.scannedChannel === "dev") {
    return gt(
      "This pairing code is for GOAT 2 Dev, not GOAT 2. Open GOAT 2 on your computer, or scan with GOAT 2 Dev on this phone.",
    );
  }
  return gt(
    "This pairing code is for GOAT 2, not GOAT 2 Dev. Open GOAT 2 Dev on your computer, or scan with GOAT 2 on this phone.",
  );
}

export function formatRejectedPairingInput(
  classified: Exclude<
    ClassifiedPairingInput,
    { readonly kind: "pen-link" | "hub-link" | "mesh-join-approve" | "temp-web-approve" }
  >,
  gt: SafeGTFn = fallbackTranslate,
): string {
  switch (classified.kind) {
    case "empty":
      return gt("Clipboard is empty. Copy a pairing link from GOAT Desktop first.");
    case "sas-code":
      return gt(
        "That looks like a 6-digit verification code. Scan the QR code or paste the pairing link first. The 6-digit code appears after connecting.",
      );
    case "approve-qr-expired":
      return classified.target === "web"
        ? gt("This temporary web login QR code expired. Request a new QR code in the browser and scan again.")
        : gt("This device approval QR code expired. Refresh the QR code on the new computer and scan again.");
    case "approve-qr-invalid":
      return gt("This approval QR code is invalid or was rejected for security reasons. Show a fresh QR code and scan again.");
    case "unrecognized":
      switch (classified.reason) {
        case "missing-pen-param":
          return gt(
            "This GOAT pairing link is incomplete. Copy the full link or show a new QR code on GOAT Desktop.",
          );
        case "non-pairing-url":
          return gt(
            "This link is not a GOAT pairing link. Open Settings › Machines › Devices that can connect › Pair a device on GOAT Desktop.",
          );
        case "not-goat-qr":
          return gt(
            "Not a GOAT pairing code. Open Settings › Machines › Devices that can connect › Pair a device on GOAT Desktop.",
          );
      }
  }
}

export function formatPenPairingError(
  error: unknown,
  gt: SafeGTFn = fallbackTranslate,
): string {
  if (error instanceof PenPairingBusyError) {
    return gt("Another pairing attempt is already in progress. Try again in a moment.");
  }
  if (error instanceof PenPairingDecodeError) {
    switch (error.code) {
      case "qr/expired":
        return gt("This pairing code expired. Show a new QR code on GOAT Desktop and try again.");
      case "qr/relay-not-allowed":
        return gt(
          "This build cannot use the relay in that QR code. Make sure GOAT Desktop and this app are on the same channel and up to date.",
        );
      case "qr/version":
        return gt(
          "This QR code requires a newer version of GOAT Mobile. Update the app and scan again.",
        );
      case "qr/link":
      case "qr/corrupt":
        return gt("This pairing code looks damaged or incomplete. Show a new QR code and scan again.");
    }
  }
  if (error instanceof Error && error.message === "this build has no Pen relay list") {
    return gt("This build is missing its Pen relay list. Reinstall or update GOAT Mobile.");
  }
  return error instanceof Error ? error.message : gt("Failed to pair with this machine.");
}

const UNREACHABLE_SERVER = "could not reach the server for pairing";
const UNREACHABLE_TAILNET =
  "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.";
const UNREACHABLE_NETWORK =
  "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again.";
const REFUSED_INVITE =
  "the machine refused this invite: it was used, expired or cancelled, or the machine runs a different GOAT channel (Dev or release) than this app";
const STREAM_CLOSED = "the pairing stream closed before the server answered";
const INTERRUPTED_PRE_202 = "interrupted before the server answered";

export interface FormattedNotPairedReason {
  readonly message: string;
  readonly showLocalNetworkSettings: boolean;
}

export function formatNotPairedReason(
  reason: string,
  options: { readonly isIos: boolean; readonly isOffline?: boolean },
  gt: SafeGTFn = fallbackTranslate,
): FormattedNotPairedReason {
  if (options.isOffline) {
    return {
      message: gt("This phone is offline. Connect to Wi-Fi or cellular, then try again."),
      showLocalNetworkSettings: false,
    };
  }
  if (reason === REFUSED_INVITE) {
    return {
      message: gt(
        "The machine refused this invite. It may already be used, expired, or from a different GOAT channel (Dev vs release). Show a new QR code on GOAT Desktop.",
      ),
      showLocalNetworkSettings: false,
    };
  }
  if (reason === UNREACHABLE_TAILNET) {
    return {
      message: gt(
        "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.",
      ),
      showLocalNetworkSettings: false,
    };
  }
  if (reason === UNREACHABLE_NETWORK) {
    if (options.isIos) {
      return {
        message: gt(
          "Can't reach this machine on your local network. Check that both devices are on the same network, the machine is awake, and Local Network access is enabled for GOAT in iOS Settings.",
        ),
        showLocalNetworkSettings: true,
      };
    }
    return {
      message: gt(
        "Can't reach this machine. Check the phone is on the same network as the machine, the machine is awake, or turn on Tailscale on both and pair again.",
      ),
      showLocalNetworkSettings: false,
    };
  }
  if (reason === UNREACHABLE_SERVER) {
    return {
      message: gt(
        "Could not reach the machine for pairing. Check that your phone is online and GOAT Desktop is awake, then try again.",
      ),
      showLocalNetworkSettings: false,
    };
  }
  if (reason === STREAM_CLOSED || reason === INTERRUPTED_PRE_202) {
    return {
      message: gt(
        "Connection dropped before the machine answered. If your network switched, try scanning or pasting again.",
      ),
      showLocalNetworkSettings: false,
    };
  }
  return {
    message: reason,
    showLocalNetworkSettings: false,
  };
}

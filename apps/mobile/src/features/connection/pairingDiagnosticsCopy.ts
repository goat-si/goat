import type { PairingDiagnosis, PairingDiagnosticStepId } from "@goat2/client-runtime/connection";
import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";

export function pairingDiagnosticStepTitle(
  id: PairingDiagnosticStepId,
  tailnet: boolean,
  gt: SafeGTFn = fallbackTranslate,
) {
  switch (id) {
    case "network":
      return tailnet ? gt("Tailscale") : gt("Network");
    case "hub":
      return gt("Hub responds");
    case "token":
      return gt("Pairing code");
  }
}

export function pairingDiagnosticsSuggestsIosLocalNetwork(
  diagnosis: PairingDiagnosis,
  isIos: boolean,
): boolean {
  return isIos && diagnosis.failedStep === "network" && !diagnosis.offline && !diagnosis.tailnet;
}

export function pairingDiagnosticsCopy(
  diagnosis: PairingDiagnosis,
  errorMessage: string,
  gt: SafeGTFn = fallbackTranslate,
  options?: { readonly isIos?: boolean },
) {
  switch (diagnosis.failedStep) {
    case "network":
      if (diagnosis.offline) {
        return gt("This phone is offline. Connect to Wi‑Fi or cellular, then try again.");
      }
      if (diagnosis.tailnet) {
        return gt(
          "Can't reach the hub over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the hub. If it is on, check the hub is awake.",
        );
      }
      if (options?.isIos) {
        return gt(
          "Can't reach this address. Check the phone is on the same network as the hub, that Local Network access is enabled for GOAT in iOS Settings, or use the hub's Tailscale QR code.",
        );
      }
      return gt(
        "Can't reach this address. Check the phone is on the same network as the hub, or use the hub's Tailscale QR code.",
      );
    case "hub":
      return gt(
        "The address answered, but not as a GOAT hub this app can use. Check the address and that GOAT on the hub is up to date.",
      );
    case "token":
      return gt(
        "The hub rejected the pairing code. It may be used or expired. Show a new QR code on the hub and scan again.",
      );
    case null:
      return errorMessage;
  }
}

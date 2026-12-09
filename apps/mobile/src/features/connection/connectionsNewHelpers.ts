import type { ConnectHubIntent } from "./connectHubIntent";
import type { CameraPermissionState } from "./PairingScanCard";

type SafeGT = (source: string) => string;

export function deriveCameraPermissionState(
  permission: {
    readonly granted: boolean;
    readonly status?: string;
    readonly canAskAgain?: boolean;
  } | null,
): CameraPermissionState {
  if (!permission) return "undetermined";
  if (permission.granted) return "granted";
  if (permission.status === "restricted") return "restricted";
  if (permission.canAskAgain === false) return "denied";
  return "undetermined";
}

export function resolveConnectionsNewCopy(
  intent: ConnectHubIntent,
  gt: SafeGT,
): { readonly title: string; readonly scanHint: string } {
  if (intent === "hub") {
    return {
      title: gt("Pair a machine"),
      scanHint: gt(
        "In GOAT Desktop, open Settings → Machines → Devices, select Pair a device, then scan the QR code.",
      ),
    };
  }
  if (intent === "change-hub") {
    return {
      title: gt("Change machine"),
      scanHint: gt(
        "In GOAT Desktop, open Settings → Machines → Devices, select Pair a device, then scan the QR code. Your current machine is removed from this phone after the new one connects.",
      ),
    };
  }
  if (intent === "add-server") {
    return {
      title: gt("Pair another machine"),
      scanHint: gt(
        "In GOAT Desktop, open Settings → Machines → Devices, select Pair a device, then scan the QR code.",
      ),
    };
  }
  return {
    title: gt("Add route"),
    scanHint: gt("Scan the code from goat pair or desktop Connections settings"),
  };
}

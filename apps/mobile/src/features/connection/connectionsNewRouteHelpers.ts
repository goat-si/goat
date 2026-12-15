import type { EnvironmentId } from "@goat2/contracts";

import type { PairingView } from "../../connection/penPairing";
import type { SafeGTFn } from "../../i18n/safeGT";
import type { ConnectHubIntent } from "./connectHubIntent";
import type { CameraPermissionState } from "./PairingScanCard";

/** After an inconclusive resume, show the saved attempt's actions again. */
export function pairingViewAfterAttempt(view: PairingView, resumedNodeId?: string): PairingView {
  return resumedNodeId && view.tag === "not-confirmed"
    ? { tag: "pending-unresolved", nodeId: resumedNodeId }
    : view;
}

export type ConnectionsNewRouteParams = {
  readonly mode?: string;
  readonly pairingUrl?: string;
  /** Pen pairing payload arriving from `goat2://pair?pen=<payload>` OS Camera QR scans. */
  readonly pen?: string;
  readonly autoConnect?: string;
  readonly routeFor?: EnvironmentId;
  /** Use the new route first: a pairing again for more access must replace the old session. */
  readonly preferRoute?: boolean;
  readonly intent?: "hub" | "change-hub" | "add-server";
  readonly replaceEnvironmentId?: EnvironmentId;
  /** Internal delivery marker added when a link retargets the already-open pairing form. */
  readonly linkDelivery?: string;
};

export function deriveCameraPermissionState(
  permission: { readonly granted: boolean; readonly status?: string; readonly canAskAgain?: boolean } | null,
): CameraPermissionState {
  if (!permission) return "undetermined";
  if (permission.granted) return "granted";
  if (permission.status === "restricted") return "restricted";
  if (permission.canAskAgain === false) return "denied";
  return "undetermined";
}

/** The parts of a pairing route that make it a new opening of the sheet. */
export function connectRouteIdentity(params: ConnectionsNewRouteParams): string {
  return JSON.stringify([
    params.mode,
    params.pairingUrl,
    params.pen,
    params.autoConnect,
    params.routeFor,
    params.intent,
    params.replaceEnvironmentId,
  ]);
}

/** The sheet's title and scan instructions for what this pairing is for. */
export function pairingScreenCopy(
  gt: SafeGTFn,
  intent: ConnectHubIntent,
): { readonly title: string; readonly scanHint: string } {
  return intent === "hub"
    ? {
        title: gt("Pair a machine"),
        scanHint: gt(
          "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code.",
        ),
      }
    : intent === "change-hub"
      ? {
          title: gt("Change machine"),
          scanHint: gt(
            "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code. Your current machine is removed from this phone after the new one connects.",
          ),
        }
      : intent === "add-server"
        ? {
            title: gt("Pair another machine"),
            scanHint: gt(
              "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code.",
            ),
          }
        : {
            title: gt("Add route"),
            scanHint: gt("Scan the code from goat pair or open Settings › Machines › Devices that can connect › Pair a device in GOAT Desktop and scan the QR code."),
          };
}

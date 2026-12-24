// The fixed English errors of device requests in the interface language. state/device.ts and state/deviceRequestError.ts
// load with the entry, which may not name a lazy catalog key (scripts/check-entry-bundle.mjs), and the Duo control
// messages come from @goat2/client, so the message is matched where it is shown. Any other text (the host's) stays as is.
import type * as Cause from "effect/Cause";
import "../i18n/groups/surfaceView.ts";
import { webT, type useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { formatEnvironmentQueryError } from "../state/query";

export const DEVICE_ERROR_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  "Device request failed.": "surfaceView.deviceRequestFailed",
  "Failed to load device state.": "surfaceView.deviceStateFailed",
  "No live GOAT host is connected for devices.": "surfaceView.deviceNoHost",
  "No live GOAT host is connected for device hub streaming.": "surfaceView.deviceNoStreamHost",
  "Host returned an empty device hub ticket.": "surfaceView.deviceEmptyTicket",
  "Host returned an empty physical iOS input ticket.": "surfaceView.deviceEmptyInputTicket",
  "Enter a valid host:port address.": "surfaceView.deviceBadAddress",
  "Enter a valid pairing code.": "surfaceView.deviceBadCode",
  "Pairing failed. Check the address and code, then try again.": "surfaceView.devicePairingFailed",
  "Invalid physical device list response.": "surfaceView.deviceBadList",
  "Device control timed out. Its position is unknown.": "surfaceView.duoTimeout",
  "Device is disconnected.": "surfaceView.duoDisconnected",
  "Device control failed. Its position is unknown.": "surfaceView.duoFailed",
};

export function deviceErrorText(message: string, t: ReturnType<typeof useWebT> = webT): string {
  const key = Object.hasOwn(DEVICE_ERROR_KEYS, message) ? DEVICE_ERROR_KEYS[message] : undefined;
  return key === undefined ? message : t(key);
}

/** A failed device command as text for a toast or an error line. */
export function formatDeviceError(cause: Cause.Cause<unknown>): string {
  return deviceErrorText(formatEnvironmentQueryError(cause));
}

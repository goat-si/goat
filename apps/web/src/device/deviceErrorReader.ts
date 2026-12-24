// The fixed English errors of device requests (state/device.ts, state/deviceRequestError.ts, and the Duo control messages
// of @goat2/client) and their catalog keys. Loads with a language other than English (../i18n/otherLanguages.ts).
import "../i18n/groups/surfaceView.ts";
import type { WebTranslationKey } from "../i18n/index.ts";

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

export function deviceErrorKey(message: string): WebTranslationKey | undefined {
  return Object.hasOwn(DEVICE_ERROR_KEYS, message) ? DEVICE_ERROR_KEYS[message] : undefined;
}

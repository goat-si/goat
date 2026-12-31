// What the popup and the options page share: their elements, and their one question to the service worker.

import { getBrowserApi } from "../browserRuntime.ts";
import { isRecord, type BridgeUiSnapshot, type UiMessage } from "../protocol.ts";

export function getEl<T extends HTMLElement = HTMLElement>(id: string): T {
  const el = document.getElementById(id);
  if (!el) throw new Error(`Missing element #${id}`);
  return el as T;
}

/** The state after the message was carried out, or null when the service worker gave no answer. */
export async function sendUiMessage(message: UiMessage): Promise<BridgeUiSnapshot | null> {
  const raw: unknown = await getBrowserApi()?.runtime.sendMessage(message).catch(() => null);
  return isRecord(raw) && raw["ok"] === true && isRecord(raw["data"])
    ? (raw["data"] as unknown as BridgeUiSnapshot)
    : null;
}

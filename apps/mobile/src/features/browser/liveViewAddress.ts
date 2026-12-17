import { normalizePreviewUrl } from "@goat2/shared/preview";

/** The host refuses longer addresses (`ScreenRelayUrl`, crates/goat2-contracts/src/screen_relay.rs). */
export const LIVE_VIEW_ADDRESS_MAX_CHARS = 8192;

export type LiveViewAddress =
  | { readonly ok: true; readonly url: string }
  | { readonly ok: false; readonly reason: "empty" | "unsupported" | "too_long" };

/**
 * What the live view's address bar sends: a bare host gets https:// (http:// for loopback), and
 * anything that is not an http or https page (javascript:, file:, data:, about:, ...) is refused
 * here before it reaches the host.
 */
export function parseLiveViewAddress(raw: string): LiveViewAddress {
  if (raw.trim().length === 0) return { ok: false, reason: "empty" };
  let url: string;
  try {
    url = normalizePreviewUrl(raw);
  } catch {
    return { ok: false, reason: "unsupported" };
  }
  if (Array.from(url).length > LIVE_VIEW_ADDRESS_MAX_CHARS) return { ok: false, reason: "too_long" };
  return { ok: true, url };
}

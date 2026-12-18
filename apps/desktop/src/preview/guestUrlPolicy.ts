import { LOCAL_PREVIEW_SCHEME, LOCAL_PREVIEW_TOKEN_PATTERN } from "./localPreviewScheme.ts";

const CONTROL_CHAR_PATTERN = /[\u0000-\u001F\u007F]/;

export interface GuestUrlPolicyOptions {
  /** Only true for tabs explicitly serving verified local-preview URLs. */
  readonly allowLocalPreview?: boolean;
}

function isVerifiedLocalPreviewUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    return parsed.protocol === `${LOCAL_PREVIEW_SCHEME}:` && LOCAL_PREVIEW_TOKEN_PATTERN.test(parsed.hostname);
  } catch {
    return false;
  }
}

/**
 * Restricts guest `<webview>` initial `src` and runtime navigation/redirect URLs strictly to
 * `http:`, `https:`, or `about:blank` (plus `goat2-local-preview:` only when explicitly opted in).
 */
export function isAllowedGuestUrl(rawUrl: unknown, options: GuestUrlPolicyOptions = {}): boolean {
  if (typeof rawUrl !== "string") return false;
  if (rawUrl === "") return true;
  if (CONTROL_CHAR_PATTERN.test(rawUrl)) return false;
  const trimmed = rawUrl.trim();
  if (trimmed !== rawUrl) return false;
  if (trimmed.toLowerCase() === "about:blank") return true;
  if (options.allowLocalPreview === true && isVerifiedLocalPreviewUrl(trimmed)) return true;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return false;
  }
  return parsed.protocol === "http:" || parsed.protocol === "https:";
}

export function isAllowedGuestAttachUrl(rawUrl: unknown, options: GuestUrlPolicyOptions = {}): boolean {
  if (rawUrl === undefined) return true;
  return isAllowedGuestUrl(rawUrl, options);
}

export function isAllowedGuestNavigationUrl(rawUrl: unknown, options: GuestUrlPolicyOptions = {}): boolean {
  return isAllowedGuestUrl(rawUrl, options);
}

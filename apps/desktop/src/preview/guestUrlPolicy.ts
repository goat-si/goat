import { LOCAL_PREVIEW_SCHEME, LOCAL_PREVIEW_TOKEN_PATTERN } from "./localPreviewScheme.ts";

const CTRL = /[\u0000-\u001F\u007F]/;

export interface GuestUrlPolicyOptions {
  readonly allowLocalPreview?: boolean;
}

export function isAllowedGuestUrl(rawUrl: unknown, options: GuestUrlPolicyOptions = {}): boolean {
  if (typeof rawUrl !== "string") return false;
  if (rawUrl === "") return true;
  if (CTRL.test(rawUrl) || rawUrl.trim() !== rawUrl) return false;
  if (rawUrl.toLowerCase() === "about:blank") return true;
  try {
    const u = new URL(rawUrl);
    if (options.allowLocalPreview && u.protocol === `${LOCAL_PREVIEW_SCHEME}:` && LOCAL_PREVIEW_TOKEN_PATTERN.test(u.hostname)) return true;
    return u.protocol === "http:" || u.protocol === "https:";
  } catch {
    return false;
  }
}

export const isAllowedGuestAttachUrl = (rawUrl: unknown, options: GuestUrlPolicyOptions = {}): boolean =>
  rawUrl === undefined || isAllowedGuestUrl(rawUrl, options);

export const isAllowedGuestNavigationUrl = (rawUrl: unknown, options: GuestUrlPolicyOptions = {}): boolean =>
  isAllowedGuestUrl(rawUrl, options);

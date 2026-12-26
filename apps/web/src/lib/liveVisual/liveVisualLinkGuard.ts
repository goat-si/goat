import type { ConfirmDialogOptions } from "@goat2/contracts";
import { normalizeSafeExternalHttpUrl } from "@goat2/client/html-render";
import { toastManager } from "~/components/ui/toast";

const MAX_PROMPT_URL_CHARS = 240;

type LiveVisualConfirmDialog = (
  message: string,
  options?: ConfirmDialogOptions,
) => Promise<boolean>;

export function reportLiveVisualOpenLinkFailure(
  cause: unknown,
  title: string,
  isUnreachableError: (error: unknown) => error is { readonly message: string },
): void {
  if (isUnreachableError(cause)) {
    toastManager.add({
      type: "error",
      title,
      description: cause.message,
    });
  } else {
    console.error(cause);
  }
}

export function currentHostOrigin(): string | undefined {
  if (typeof window === "undefined") return undefined;
  const origin = window.location?.origin;
  if (typeof origin === "string" && origin.length > 0 && origin !== "null") {
    return origin;
  }
  const href = window.location?.href;
  if (typeof href !== "string" || href.length === 0) return undefined;
  try {
    const parsed = new URL(href);
    return parsed.origin !== "null" ? parsed.origin : undefined;
  } catch {
    return undefined;
  }
}

export function resolveSafeLiveVisualLink(rawHref: unknown): string | undefined {
  return normalizeSafeExternalHttpUrl(rawHref, {
    currentOrigin: currentHostOrigin() ?? null,
  });
}

export function formatExternalLinkForConfirm(safeHref: string): string {
  if (safeHref.length <= MAX_PROMPT_URL_CHARS) return safeHref;
  return `${safeHref.slice(0, MAX_PROMPT_URL_CHARS - 1)}…`;
}

export function sanitizeConfirmTitleLabel(raw: string): string {
  return raw.replace(/[\r\n\u0000-\u001f\u007f]+/g, " ").replace(/\s+/g, " ").trim();
}

export function formatExternalLinkConfirmMessage(
  promptTitle: string,
  safeHref: string,
): string {
  const trimmed = sanitizeConfirmTitleLabel(promptTitle);
  const header = /[?？]$/.test(trimmed) ? trimmed : `${trimmed}?`;
  return `${header}\n\n${formatExternalLinkForConfirm(safeHref)}`;
}

export function formatFollowUpConfirmMessage(
  promptTitle: string,
  prompt: string,
): string {
  const trimmed = sanitizeConfirmTitleLabel(promptTitle);
  const header = /[?？]$/.test(trimmed) ? trimmed : `${trimmed}?`;
  return `${header}\n\n${prompt.trim()}`;
}

/**
 * Requires an explicit host-side user confirmation before opening an external link requested
 * from an untrusted sandboxed visual iframe (defeats borrowed user activation where frame
 * scripts piggyback on transient `navigator.userActivation.isActive`). Fails closed.
 */
export async function confirmLiveVisualExternalLink(
  safeHref: string,
  promptTitle: string,
  confirmDialog: LiveVisualConfirmDialog | undefined,
): Promise<boolean> {
  if (!confirmDialog) return false;
  try {
    const confirmed = await confirmDialog(
      formatExternalLinkConfirmMessage(promptTitle, safeHref),
      { initialFocus: "cancel" },
    );
    return confirmed === true;
  } catch {
    return false;
  }
}

type LiveVisualThemedConfirmRequester = (
  message: string,
  options?: ConfirmDialogOptions,
) => Promise<boolean> | undefined;

/**
 * Requires an explicit themed host-side user confirmation showing the exact follow-up prompt
 * before sending a `goat/follow-up` message from an untrusted live-html iframe. Never falls back
 * to `window.confirm`; fails closed when no themed ConfirmDialogHost is mounted.
 */
export async function confirmLiveVisualFollowUp(
  prompt: string,
  promptTitle: string,
  requestConfirm: LiveVisualThemedConfirmRequester,
): Promise<boolean> {
  const trimmedPrompt = prompt.trim();
  if (trimmedPrompt.length === 0) return false;
  try {
    const pending = requestConfirm(
      formatFollowUpConfirmMessage(promptTitle, trimmedPrompt),
      { initialFocus: "cancel" },
    );
    if (pending === undefined) return false;
    const confirmed = await pending;
    return confirmed === true;
  } catch {
    return false;
  }
}

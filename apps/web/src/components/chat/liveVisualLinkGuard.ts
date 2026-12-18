import { normalizeSafeExternalHttpUrl } from "@goat2/client/html-render";
import { isEnvironmentUrlUnreachableError } from "~/browser/openEnvironmentUrl";
import { toastManager } from "~/components/ui/toast";
import { readLocalApi } from "~/localApi";

const MAX_PROMPT_URL_CHARS = 240;

export function reportLiveVisualOpenLinkFailure(cause: unknown, title: string): void {
  if (isEnvironmentUrlUnreachableError(cause)) {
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

export function formatExternalLinkConfirmMessage(
  promptTitle: string,
  safeHref: string,
): string {
  const trimmed = promptTitle.trim();
  const header = trimmed.endsWith("?") ? trimmed : `${trimmed}?`;
  return `${header}\n\n${formatExternalLinkForConfirm(safeHref)}`;
}

/**
 * Requires an explicit host-side user confirmation before opening an external link requested
 * from an untrusted sandboxed visual iframe (defeats borrowed user activation where frame
 * scripts piggyback on transient `navigator.userActivation.isActive`). Fails closed.
 */
export async function confirmLiveVisualExternalLink(
  safeHref: string,
  promptTitle: string,
): Promise<boolean> {
  const localApi = readLocalApi();
  if (!localApi) return false;
  try {
    const confirmed = await localApi.dialogs.confirm(
      formatExternalLinkConfirmMessage(promptTitle, safeHref),
      { initialFocus: "cancel" },
    );
    return confirmed === true;
  } catch {
    return false;
  }
}

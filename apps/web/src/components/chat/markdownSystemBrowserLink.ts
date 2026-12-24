import type { EnvironmentId } from "@goat2/contracts";

import {
  isEnvironmentUrlUnreachableError,
  openEnvironmentUrlExternally,
  urlNeedsEnvironmentRoute,
} from "~/browser/openEnvironmentUrl";
import { isWebUrl } from "~/browser/webUrl";
import { isElectronRenderer } from "~/electronEnv";
import { readLocalApi } from "~/localApi";
import { isLocalEditorFileHref } from "~/markdown-links";

import { stackedThreadToast, toastManager } from "../ui/toast";
import { reportMarkdownActionFailure } from "./markdownActionFailure";
import { webT } from "../../i18n/index.ts";

// Thread links come from the environment, so its loopback servers open at the environment's address.
export function openMarkdownLinkExternally(
  environmentId: EnvironmentId | null,
  target: string,
): Promise<void> {
  const normalized = absoluteLinkUrl(target);
  if (environmentId !== null) return openEnvironmentUrlExternally(environmentId, normalized);
  return readLocalApi()?.shell.openExternal(normalized) ?? Promise.resolve();
}

export function reportMarkdownExternalOpenFailure(target: string, cause: unknown): void {
  reportMarkdownActionFailure({ operation: "open-link-external", target }, cause);
  if (!isEnvironmentUrlUnreachableError(cause)) return;
  toastManager.add(
    stackedThreadToast({ type: "error", title: webT("chat.visualOpenFailed"), description: cause.message }),
  );
}

function markdownLinkNeedsEnvironmentRoute(
  environmentId: EnvironmentId | null,
  href: string,
): boolean {
  return urlNeedsEnvironmentRoute(environmentId, absoluteLinkUrl(href));
}

export function openMarkdownLinkInSystemBrowser(environmentId: EnvironmentId | null, href: string) {
  void openMarkdownLinkExternally(environmentId, href).catch((cause: unknown) =>
    reportMarkdownExternalOpenFailure(href, cause),
  );
}

// Protocol-relative links (//example.com) keep http(s) on web pages and default to https: on custom desktop schemes.
function absoluteLinkUrl(href: string): string {
  if (!href.startsWith("//")) return href;
  const protocol =
    typeof window !== "undefined" &&
    (window.location.protocol === "http:" || window.location.protocol === "https:")
      ? window.location.protocol
      : "https:";
  return `${protocol}${href}`;
}

export function markdownLinkNeedsExternalBridge(
  environmentId: EnvironmentId | null,
  href: string,
  altKey: boolean,
): boolean {
  const normalized = absoluteLinkUrl(href);
  // Desktop routes http(s) web links, Alt-clicks, and editor links over the authenticated openExternal bridge
  // instead of relying on target="_blank" -> window.open.
  return (
    (isElectronRenderer() && (altKey || isLocalEditorFileHref(href) || isWebUrl(normalized))) ||
    markdownLinkNeedsEnvironmentRoute(environmentId, href)
  );
}

/** Middle clicks skip onClick, so desktop web/editor links and loopback links open over the bridge here. */
export function handleMarkdownLinkAuxClick(
  event: { readonly button: number; preventDefault(): void },
  environmentId: EnvironmentId | null,
  href: string | undefined,
): void {
  if (
    event.button !== 1 ||
    !href ||
    !(
      (isElectronRenderer() && (isLocalEditorFileHref(href) || isWebUrl(absoluteLinkUrl(href)))) ||
      markdownLinkNeedsEnvironmentRoute(environmentId, href)
    )
  )
    return;
  event.preventDefault();
  openMarkdownLinkInSystemBrowser(environmentId, href);
}

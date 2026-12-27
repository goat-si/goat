// Cmd+click on macOS, Ctrl+click on Windows and Linux, and middle-click open a pull request card in the system
// browser; a plain click keeps opening GOAT's built-in PR view (devlog 2026-12-09-pr-card-modifier-click-external-browser).
// The URL goes through openExternalUrl, which runs safeHttpUrl and refuses unsafe schemes, credentials and control
// characters before the desktop shell bridge (main process re-checks it) or window.open on the web.
import type { MouseEvent } from "react";
import { webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import { toastManager } from "../components/ui/toast";
import { openExternalUrl } from "../surfaces.shell.ts";

export interface PullRequestClickLike {
  readonly button: number;
  readonly detail: number;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
}

/** "system": open the system browser. "ignore": swallow the click. "app": open GOAT's built-in PR view. */
export type PullRequestClickTarget = "system" | "ignore" | "app";

function currentPlatform(): string {
  return typeof navigator === "undefined" ? "" : navigator.platform;
}

/**
 * Where a click on a PR card goes. On macOS Chromium still fires a primary click for Ctrl+click while it opens the
 * context menu, so that chord opens nothing. Keyboard activation (detail 0) stays in the app, like the Enter path.
 */
export function pullRequestClickTarget(
  event: PullRequestClickLike,
  platform: string = currentPlatform(),
): PullRequestClickTarget {
  if (event.button === 1) return "system";
  if (event.button !== 0 || event.detail === 0) return "app";
  if (isMacPlatform(platform)) {
    if (event.metaKey) return "system";
    return event.ctrlKey ? "ignore" : "app";
  }
  return event.ctrlKey ? "system" : "app";
}

/** "⌘" on macOS, "Ctrl" on Windows and Linux, for the card tooltip hint; same platform test as the click. */
export function systemBrowserClickModifier(platform: string = currentPlatform()): string {
  return isMacPlatform(platform) ? "⌘" : "Ctrl";
}

/** Opens the URL in the system browser; a rejected URL or a failed open shows an error toast. */
export function openPullRequestInSystemBrowser(url: string): void {
  void openExternalUrl(url).catch((error: unknown) => {
    toastManager.add({
      type: "error",
      title: webT("pullRequestPanel.openLinkFailedTitle"),
      description: error instanceof Error ? localizeHostError(error.message) : webT("pullRequestPanel.genericError"),
    });
  });
}

/**
 * Handles the system-browser and ignored clicks and returns true, so the caller skips the built-in open. The event is
 * consumed first, so neither the built-in view nor a parent row handler also runs.
 */
export function openPullRequestInSystemBrowserOnClick(
  event: PullRequestClickLike & { preventDefault(): void; stopPropagation(): void },
  url: string,
  onSystemBrowser?: () => void,
): boolean {
  const target = pullRequestClickTarget(event);
  if (target === "app") return false;
  event.preventDefault();
  event.stopPropagation();
  if (target === "system") {
    openPullRequestInSystemBrowser(url);
    onSystemBrowser?.();
  }
  return true;
}

/**
 * Click handlers for a PR card: a plain click runs openInApp; Cmd/Ctrl+click and middle-click open the system browser
 * and then run onSystemBrowser (a popover closes itself there). The middle-button mousedown default is prevented so
 * Windows autoscroll and Linux primary-selection paste do not arm under the card.
 */
export function pullRequestCardClickProps<T extends HTMLElement>(
  url: string,
  openInApp: (event: MouseEvent<T>) => void,
  onSystemBrowser?: () => void,
) {
  return {
    onClick: (event: MouseEvent<T>) => {
      if (openPullRequestInSystemBrowserOnClick(event, url, onSystemBrowser)) return;
      openInApp(event);
    },
    onAuxClick: (event: MouseEvent<T>) => {
      if (event.button === 1) openPullRequestInSystemBrowserOnClick(event, url, onSystemBrowser);
    },
    onMouseDown: (event: MouseEvent<T>) => {
      if (event.button === 1) event.preventDefault();
    },
  };
}


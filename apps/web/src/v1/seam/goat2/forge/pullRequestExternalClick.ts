// Cmd+click on macOS, Ctrl+click on Windows and Linux, and middle-click open a pull request card in the system
// browser; a plain click keeps opening GOAT's built-in PR view (devlog 2026-12-09-pr-card-modifier-click-external-browser).
// The URL goes through openExternalUrl, which runs safeHttpUrl and refuses unsafe schemes, credentials and control
// characters before goat2Desktop.openExternal (desktop) or window.open (web).
import type { MouseEvent } from "react";
import { webT } from "../../../../i18n/index.ts";
import { isMacPlatform } from "../../../../ui-state/shortcuts.ts";
import { toastManager } from "../../../components/ui/toast";
import { openExternalUrl } from "../surfaces";

export interface PullRequestClickLike {
  readonly button: number;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
}

function currentPlatform(): string {
  return typeof navigator === "undefined" ? "" : navigator.platform;
}

/** Whether a click on a PR card asks for the system browser. Mac Ctrl+click is the context menu gesture, not this. */
export function isSystemBrowserClick(event: PullRequestClickLike, platform: string = currentPlatform()): boolean {
  if (event.button === 1) return true;
  if (event.button !== 0) return false;
  return isMacPlatform(platform) ? event.metaKey : event.ctrlKey;
}

/** "⌘" on macOS, "Ctrl" on Windows and Linux, for the card tooltip hint. */
export function systemBrowserClickModifier(platform: string = currentPlatform()): string {
  return isMacPlatform(platform) ? "⌘" : "Ctrl";
}

/**
 * Opens the pull request in the system browser when the click asks for it and returns true, so the caller skips the
 * built-in open. The event is consumed first, so neither the built-in view nor a parent row handler also runs.
 */
export function openPullRequestInSystemBrowserOnClick(
  event: PullRequestClickLike & { preventDefault(): void; stopPropagation(): void },
  url: string,
): boolean {
  if (!isSystemBrowserClick(event)) return false;
  event.preventDefault();
  event.stopPropagation();
  void openExternalUrl(url).catch((error: unknown) => {
    toastManager.add({
      type: "error",
      title: webT("pullRequestPanel.openLinkFailedTitle"),
      description: error instanceof Error ? error.message : webT("pullRequestPanel.genericError"),
    });
  });
  return true;
}

/**
 * Click handlers for a PR card: a plain click runs openInApp; Cmd/Ctrl+click and middle-click open the system browser.
 * Middle mousedown is prevented so Windows and Linux do not start autoscroll in the scrolling list under the card.
 */
export function pullRequestCardClickProps<T extends HTMLElement>(
  url: string,
  openInApp: (event: MouseEvent<T>) => void,
) {
  return {
    onClick: (event: MouseEvent<T>) => {
      if (openPullRequestInSystemBrowserOnClick(event, url)) return;
      openInApp(event);
    },
    onAuxClick: (event: MouseEvent<T>) => {
      openPullRequestInSystemBrowserOnClick(event, url);
    },
    onMouseDown: (event: MouseEvent<T>) => {
      if (event.button === 1) event.preventDefault();
    },
  };
}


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

export type PullRequestClickTarget = "system" | "ignore" | "app";

function currentPlatform(): string {
  return typeof navigator === "undefined" ? "" : navigator.platform;
}

// Chromium on macOS fires a primary click when Ctrl+click opens the context menu.
// Ignore it, but keep keyboard activation (detail 0) in the app.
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

export function systemBrowserClickModifier(platform: string = currentPlatform()): string {
  return isMacPlatform(platform) ? "⌘" : "Ctrl";
}

export function openPullRequestInSystemBrowser(url: string): void {
  void openExternalUrl(url).catch((error: unknown) => {
    toastManager.add({
      type: "error",
      title: webT("pullRequestPanel.openLinkFailedTitle"),
      description: error instanceof Error ? localizeHostError(error.message) : webT("pullRequestPanel.genericError"),
    });
  });
}

/** Consume external and ignored clicks before either the built-in view or a parent row can handle them. */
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

/** Suppress middle-button mousedown to prevent Windows autoscroll and Linux primary-selection paste. */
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


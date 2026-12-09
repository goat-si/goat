import type { BrowserOwnersState } from "@goat/client-runtime/goat2/browser-owners";

import type { SafeGTFn } from "../../i18n/safeGT";
import type { Goat2PhoneCapability } from "../../state/goat2PhoneCapabilities";
import {
  LIVE_ACCESS_REFUSAL_REASONS,
  liveAccessOffMessage,
  liveAccessRevokedMessage,
  liveAccessViewOnlyMessage,
} from "../settings/remoteLiveAccess/remoteLiveAccess.logic";

export type Goat2LiveViewSurface = "browser" | "desktop";

export type Goat2LiveViewNormalizedController = "you" | "agent" | "anotherViewer" | "none";

export type Goat2LiveViewUnavailableIcon =
  | "lock"
  | "person.crop.circle"
  | "slash.circle"
  | "globe"
  | "desktopcomputer"
  | "wifi.slash"
  | "exclamationmark.triangle";

export interface Goat2LiveViewUnavailablePresentation {
  readonly icon: Goat2LiveViewUnavailableIcon;
  readonly message: string;
}

export interface Goat2SelectableBrowserTab {
  readonly tabId: string;
  readonly owner: string;
}

export function requiredPreviewFrameCapability(
  surface: Goat2LiveViewSurface,
): Goat2PhoneCapability {
  return surface === "browser" ? "browser_preview_frames" : "preview_frames";
}

export function requiredLiveControlCapability(
  surface: Goat2LiveViewSurface,
): Goat2PhoneCapability {
  return surface === "browser" ? "live_view_control" : "desktop_live_view_control";
}

export function normalizeLiveViewController(
  controller: string | undefined,
): Goat2LiveViewNormalizedController {
  if (controller === "you") return "you";
  if (controller === "agent") return "agent";
  if (controller === "anotherViewer" || controller === "another-viewer") {
    return "anotherViewer";
  }
  return "none";
}

export function classifyLiveViewError(error: unknown): string {
  if (typeof error === "object" && error !== null) {
    const rec = error as {
      readonly _tag?: unknown;
      readonly code?: unknown;
      readonly reason?: unknown;
    };
    const tag = typeof rec._tag === "string" ? rec._tag : "";
    const code = typeof rec.code === "string" ? rec.code : "";
    const reason = typeof rec.reason === "string" ? rec.reason : "";

    // The owner's remote live access refused or ended this view (live_access_off / _view_only / _revoked).
    if (LIVE_ACCESS_REFUSAL_REASONS.has(reason)) return reason;
    if (LIVE_ACCESS_REFUSAL_REASONS.has(code)) return code;
    if (tag === "Goat2WireClosedError" || code === "disconnected" || reason === "disconnected") {
      return "disconnected";
    }
    if (
      code === "not_authorized" ||
      reason === "not_authorized" ||
      code === "permission_denied" ||
      reason === "permission_denied"
    ) {
      return "permission_denied";
    }
    if (
      code === "remote_unsupported" ||
      reason === "remote_unsupported" ||
      code === "remote_preview_unsupported" ||
      reason === "remote_preview_unsupported"
    ) {
      return "remote_unsupported";
    }
    if (
      code === "unsupported" ||
      reason === "unsupported" ||
      code === "not_available" ||
      reason === "not_available"
    ) {
      return "host_unsupported";
    }
  }
  return "unavailable";
}

export function describeLiveViewUnavailable(
  reason: string,
  surface: Goat2LiveViewSurface,
  gt: SafeGTFn,
): Goat2LiveViewUnavailablePresentation {
  switch (reason) {
    case "private":
      return {
        icon: "lock",
        message: gt("Hidden for privacy while sensitive content is on screen."),
      };
    case "paused":
    case "person_in_control":
      return {
        icon: "person.crop.circle",
        message: gt("A person is in control"),
      };
    case "stopped":
      return {
        icon: "slash.circle",
        message: surface === "desktop" ? gt("Computer use stopped") : gt("Live view stopped."),
      };
    case "windowGone":
      return {
        icon: surface === "browser" ? "globe" : "desktopcomputer",
        message: surface === "browser" ? gt("This tab was closed.") : gt("The window is closed."),
      };
    case "windowUnknown":
      return {
        icon: surface === "browser" ? "globe" : "desktopcomputer",
        message:
          surface === "browser"
            ? gt("Waiting for browser tab...")
            : gt("Waiting for the agent's window..."),
      };
    case "screenRecordingNotGranted":
      return {
        icon: "lock",
        message: gt("Allow Screen Recording on the host to view live frames."),
      };
    case "appNotApproved":
      return {
        icon: "lock",
        message: gt("This app is not approved for the agent."),
      };
    case "host_unsupported":
    case "unsupported":
      return {
        icon: "slash.circle",
        message:
          surface === "browser"
            ? gt("Live browser view is not enabled on this host.")
            : gt("Live view is not supported on this host."),
      };
    case "remote_unsupported":
      return {
        icon: "slash.circle",
        message: gt("Update the paired host to view live frames from remote machines."),
      };
    case "permission_denied":
    case "not_authorized":
      return {
        icon: "lock",
        message: gt("This device does not have permission to view live frames."),
      };
    case "live_access_off":
      return { icon: "lock", message: liveAccessOffMessage(surface, gt) };
    case "live_access_view_only":
      return { icon: "lock", message: liveAccessViewOnlyMessage(surface, gt) };
    case "live_access_revoked":
      return { icon: "lock", message: liveAccessRevokedMessage(gt) };
    case "disconnected":
      return {
        icon: "wifi.slash",
        message: gt("Browser viewer stopped. Reconnect to try again."),
      };
    default:
      return {
        icon: "exclamationmark.triangle",
        message: gt("Browser viewer could not load. Reconnect to try again."),
      };
  }
}

/**
 * Resolves selectable GOAT 2 browser tabs and the active tab id without ever exposing page
 * titles or URLs (Rule 6). Before owner replay finishes, preserves `selectedTabId` so frame
 * subscription starts immediately; once ready, falls back deterministically when the selected
 * tab closes while keeping person-owned tabs selectable.
 */
export function selectGoat2BrowserTabs(
  owners: BrowserOwnersState | null,
  selectedTabId: string | null,
): {
  readonly tabs: ReadonlyArray<Goat2SelectableBrowserTab>;
  readonly activeTabId: string | null;
} {
  if (!owners || !owners.ready) {
    return { tabs: [], activeTabId: selectedTabId };
  }
  const tabs: Goat2SelectableBrowserTab[] = Object.values(owners.tabs)
    .map((entry) => ({ tabId: entry.tabId, owner: entry.owner }))
    .sort((a, b) => {
      const aRank = a.owner === "agent" ? 0 : 1;
      const bRank = b.owner === "agent" ? 0 : 1;
      if (aRank !== bRank) return aRank - bRank;
      return a.tabId.localeCompare(b.tabId);
    });
  if (selectedTabId !== null && tabs.some((entry) => entry.tabId === selectedTabId)) {
    return { tabs, activeTabId: selectedTabId };
  }
  return { tabs, activeTabId: tabs[0]?.tabId ?? null };
}

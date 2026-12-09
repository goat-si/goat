// Remote live access on the phone (owner 2026-12-09, opt-out; docs/DECISIONS.md 2026-12-09). The paired host's
// HostSettings.remoteLiveAccess says how far other machines and paired phones reach its devices, desktop and browser.
// A paired phone can only read it: update_settings is LocalUiOnly on the phone socket (#4818), so a person changes it
// in GOAT on that machine. These helpers are pure so the preview screens and Settings share one reading.
import type {
  Goat2LiveAccessMode,
  Goat2LiveAccessSurface,
  Goat2RemoteLiveAccess,
} from "@goat/client-runtime/goat2/remote-live-access";

import type { SafeGTFn } from "../../../i18n/safeGT";

export type { Goat2LiveAccessMode, Goat2LiveAccessSurface, Goat2RemoteLiveAccess };

/**
 * loading: no session yet. unsupported: not a GOAT 2 session (a GOAT 1 server has no such setting).
 * unavailable: the host refused or dropped the read. outdated: a GOAT 2 host without live_access/1, which neither
 * stores nor enforces the setting. supported: the host's current modes.
 */
export type MobileRemoteLiveAccess =
  | { readonly status: "loading" }
  | { readonly status: "unsupported" }
  | { readonly status: "unavailable" }
  | { readonly status: "outdated" }
  | { readonly status: "supported"; readonly access: Goat2RemoteLiveAccess };

export const LIVE_ACCESS_SURFACES: ReadonlyArray<Goat2LiveAccessSurface> = ["devices", "desktop", "browser"];

/** Refusal reasons the host sends for a remote live request (goat2-host-kit live_access.rs LiveAccessDenied). */
export const LIVE_ACCESS_REFUSAL_REASONS: ReadonlySet<string> = new Set([
  "live_access_off",
  "live_access_view_only",
  "live_access_revoked",
]);

const isMode = (value: unknown): value is Goat2LiveAccessMode =>
  value === "off" || value === "view" || value === "control";

/** Reads one item of goat2.subscribeRemoteLiveAccess; anything else is an unavailable answer. */
export function remoteLiveAccessFromHost(value: unknown): MobileRemoteLiveAccess {
  if (typeof value !== "object" || value === null) return { status: "unavailable" };
  const record = value as { readonly state?: unknown; readonly access?: unknown };
  if (record.state === "outdated") return { status: "outdated" };
  if (record.state !== "supported" || typeof record.access !== "object" || record.access === null) {
    return { status: "unavailable" };
  }
  const access = record.access as Record<string, unknown>;
  if (!LIVE_ACCESS_SURFACES.every((surface) => isMode(access[surface]))) return { status: "unavailable" };
  return {
    status: "supported",
    access: {
      devices: access.devices as Goat2LiveAccessMode,
      desktop: access.desktop as Goat2LiveAccessMode,
      browser: access.browser as Goat2LiveAccessMode,
    },
  };
}

export interface LiveAccessPreviewGate {
  /** Set when the paired host shares nothing of this surface: the preview must not open. */
  readonly blockReason: "live_access_off" | null;
  /** The paired host lets this phone watch the surface but not take control or send input. */
  readonly viewOnly: boolean;
}

const OPEN_GATE: LiveAccessPreviewGate = { blockReason: null, viewOnly: false };

/**
 * What the paired host's setting means for a live view on it. A thread on another machine is reached through the
 * paired host but governed by that machine's own setting, which a phone cannot read: its refusals arrive as
 * live_access_* reasons instead, so the gate stays open. Hosts that do not enforce the setting stay open too.
 */
export function liveAccessPreviewGate(
  access: MobileRemoteLiveAccess,
  surface: Goat2LiveAccessSurface,
  remoteThread: boolean,
): LiveAccessPreviewGate {
  if (remoteThread || access.status !== "supported") return OPEN_GATE;
  const mode = access.access[surface];
  if (mode === "off") return { blockReason: "live_access_off", viewOnly: false };
  return mode === "view" ? { blockReason: null, viewOnly: true } : OPEN_GATE;
}

export function liveAccessSurfaceLabel(surface: Goat2LiveAccessSurface, gt: SafeGTFn): string {
  switch (surface) {
    case "devices":
      return gt("Devices");
    case "desktop":
      return gt("Desktop");
    case "browser":
      return gt("Browser");
  }
}

export function liveAccessModeLabel(mode: Goat2LiveAccessMode, gt: SafeGTFn): string {
  switch (mode) {
    case "control":
      return gt("Watch and control");
    case "view":
      return gt("View only");
    case "off":
      return gt("Off");
  }
}

/** Shown when the paired host shares nothing of the surface. */
export function liveAccessOffMessage(surface: Goat2LiveAccessSurface, gt: SafeGTFn): string {
  switch (surface) {
    case "devices":
      return gt("This machine does not share its phones and simulators with other devices.");
    case "desktop":
      return gt("This machine does not share its desktop with other devices.");
    case "browser":
      return gt("This machine does not share its browser tabs with other devices.");
  }
}

/** Shown when the paired host lets this phone watch the surface but not control it. */
export function liveAccessViewOnlyMessage(surface: Goat2LiveAccessSurface, gt: SafeGTFn): string {
  switch (surface) {
    case "devices":
      return gt("View only. This machine lets other devices watch its phones and simulators but not control them.");
    case "desktop":
      return gt("View only. This machine lets other devices watch its desktop but not control it.");
    case "browser":
      return gt("View only. This machine lets other devices watch its browser tabs but not control them.");
  }
}

export function liveAccessRevokedMessage(gt: SafeGTFn): string {
  return gt("Live access on this machine changed. Open the live view again.");
}

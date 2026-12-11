// The paired host's remote live access, read-only on the phone (owner 2026-12-09, opt-out; devlog
// docs/design/devlog/2026-12-09-live-access-opt-out-s1-s2-s10.md). The method name, the hello capability and the
// normalization the phone and the session share; the session's feed is subscribeGoat2RemoteLiveAccess in
// @goat2/client-runtime (goat2/remoteLiveAccessMethods.ts).

export const GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD = "goat2.subscribeRemoteLiveAccess" as const;
/** Hello capability of a host that enforces remoteLiveAccess (goat2_contracts::LIVE_ACCESS_CAPABILITY). */
export const GOAT2_LIVE_ACCESS_CAPABILITY = "live_access/1" as const;

export type Goat2LiveAccessMode = "off" | "view" | "control";
export type Goat2LiveAccessSurface = "devices" | "desktop" | "browser";
export type Goat2RemoteLiveAccess = Readonly<Record<Goat2LiveAccessSurface, Goat2LiveAccessMode>>;

/**
 * outdated: the host does not advertise live_access/1, so it neither stores nor enforces the setting.
 * supported: the host's current modes.
 */
export type Goat2RemoteLiveAccessState =
  | { readonly state: "outdated" }
  | { readonly state: "supported"; readonly access: Goat2RemoteLiveAccess };

export const GOAT2_LIVE_ACCESS_SURFACES: ReadonlyArray<Goat2LiveAccessSurface> = ["devices", "desktop", "browser"];
const isMode = (value: unknown): value is Goat2LiveAccessMode =>
  value === "off" || value === "view" || value === "control";

/** A missing surface is control, the contract default (RemoteLiveAccess fields are serde(default)). */
export function normalizeGoat2RemoteLiveAccess(value: unknown): Goat2RemoteLiveAccess {
  const record = typeof value === "object" && value !== null ? (value as Record<string, unknown>) : {};
  const mode = (surface: Goat2LiveAccessSurface): Goat2LiveAccessMode => {
    const raw = record[surface];
    return isMode(raw) ? raw : "control";
  };
  return { devices: mode("devices"), desktop: mode("desktop"), browser: mode("browser") };
}

/** Two answers that read the same; the feed drops a repeat. */
export function sameGoat2RemoteLiveAccess(left: Goat2RemoteLiveAccessState, right: Goat2RemoteLiveAccessState): boolean {
  return left.state === right.state &&
    (left.state !== "supported" ||
      (right.state === "supported" && GOAT2_LIVE_ACCESS_SURFACES.every((surface) => left.access[surface] === right.access[surface])));
}

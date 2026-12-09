// The paired host's remote live access, read-only on the phone (owner 2026-12-09, opt-out; devlog
// docs/design/devlog/2026-12-09-live-access-opt-out-s1-s2-s10.md). A paired phone can neither change
// HostSettings.remoteLiveAccess (update_settings is LocalUiOnly on the phone socket) nor read another
// machine's settings, so this reads only the paired host's own modes, from its settings feed.
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import type { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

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

const SURFACES: ReadonlyArray<Goat2LiveAccessSurface> = ["devices", "desktop", "browser"];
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

const sameAccess = (left: Goat2RemoteLiveAccessState, right: Goat2RemoteLiveAccessState) =>
  left.state === right.state &&
  (left.state !== "supported" ||
    (right.state === "supported" && SURFACES.every((surface) => left.access[surface] === right.access[surface])));

/** The paired host's remote live access: one answer for an outdated host, every change for a current one. */
export function subscribeGoat2RemoteLiveAccess(wire: Wire): Stream.Stream<Goat2RemoteLiveAccessState, unknown> {
  return Stream.unwrap(
    wire.hello.pipe(
      Effect.map((hello) =>
        hello.hello.capabilities.includes(GOAT2_LIVE_ACCESS_CAPABILITY)
          ? wire.subscribe({ type: "subscribe_settings" }).pipe(
              Stream.filter((frame) => frame.type === "settings"),
              Stream.map(
                (frame): Goat2RemoteLiveAccessState => ({
                  state: "supported",
                  access: normalizeGoat2RemoteLiveAccess(
                    frame.type === "settings" ? frame.settings.remoteLiveAccess : undefined,
                  ),
                }),
              ),
              Stream.changesWith(sameAccess),
            )
          : Stream.succeed<Goat2RemoteLiveAccessState>({ state: "outdated" }),
      ),
    ),
  );
}

export const registerGoat2RemoteLiveAccessMethods = () => ({
  [GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD]: (wire: Wire) => subscribeGoat2RemoteLiveAccess(wire),
});

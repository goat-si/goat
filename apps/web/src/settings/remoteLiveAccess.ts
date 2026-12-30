// The settings stream forwards the owner’s JSON unchanged, so remoteLiveAccess signals live_access/1 support.
// Older targets omit it and writes can still fail with remote_outdated.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { HostSettings, LiveAccessMode, RemoteLiveAccess, RemoteLiveAccessPatch } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";

export const LIVE_ACCESS_SURFACES = ["devices", "desktop", "browser"] as const;
export type LiveAccessSurface = (typeof LIVE_ACCESS_SURFACES)[number];
/** In the host's order: off < view < control. */
export const LIVE_ACCESS_MODES: ReadonlyArray<LiveAccessMode> = ["off", "view", "control"];

export type ResolvedLiveAccess = Readonly<Record<LiveAccessSurface, LiveAccessMode>>;

/** Both hosts must support the setting or the home host may drop the change.
 * Keep All environments read-only because partial updates could leave access open on some machines. */
export type LiveAccessSupport = "loading" | "ready" | "target_outdated" | "home_outdated" | "all_environments";

/** true: these settings come from a host that knows remoteLiveAccess; false: an older one; null: no settings yet. */
export function knowsLiveAccess(settings: HostSettings | null | undefined): boolean | null {
  if (!settings) return null;
  return Object.prototype.hasOwnProperty.call(settings, "remoteLiveAccess");
}

/** Every surface's mode; an absent one reads as control, as on the host (serde default). */
export function resolveRemoteLiveAccess(value: RemoteLiveAccess | null | undefined): ResolvedLiveAccess {
  return {
    devices: value?.devices ?? "control",
    desktop: value?.desktop ?? "control",
    browser: value?.browser ?? "control",
  };
}

export function liveAccessSupport(input: {
  readonly target: HostSettings | null;
  /** knowsLiveAccess of this app's own host (only read when the target is another machine). */
  readonly home: boolean | null;
  readonly isRemote: boolean;
  readonly isAllEnvironments?: boolean;
}): LiveAccessSupport {
  if (input.isAllEnvironments) return "all_environments";
  const target = knowsLiveAccess(input.target);
  if (target === null) return "loading";
  if (!target) return "target_outdated";
  if (!input.isRemote) return "ready";
  if (input.home === null) return "loading";
  return input.home ? "ready" : "home_outdated";
}

export function liveAccessPatch(surface: LiveAccessSurface, mode: LiveAccessMode): { readonly remoteLiveAccess: RemoteLiveAccessPatch } {
  return { remoteLiveAccess: { [surface]: mode } };
}

type SettingsWatchable = Pick<HostClient, "watchSettings">;

const homeWatch = createClientWatch<"remoteLiveAccess", boolean | null>();

const noSubscription = (): (() => void) => () => {};
// One subscribe function per client, so React keeps one subscription across renders (a new function each render would
// stop and restart the settings feed, whose first answer renders again).
const subscribers = new WeakMap<SettingsWatchable, (onChange: () => void) => () => void>();

function subscriberFor(client: SettingsWatchable | null): (onChange: () => void) => () => void {
  if (!client || typeof client.watchSettings !== "function") return noSubscription;
  let subscribe = subscribers.get(client);
  if (!subscribe) {
    subscribe = (onChange) =>
      homeWatch.subscribe(client, "remoteLiveAccess", (emit) => client.watchSettings((settings) => emit(knowsLiveAccess(settings))), onChange);
    subscribers.set(client, subscribe);
  }
  return subscribe;
}

export function useHomeKnowsLiveAccess(client: SettingsWatchable | null): boolean | null {
  return useSyncExternalStore(
    subscriberFor(client),
    () => (client ? homeWatch.read(client, "remoteLiveAccess") : null),
    () => null,
  );
}

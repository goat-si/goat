// Settings > Computer use > Remote live access (owner 2026-12-09 opt-out; S1/S2 in #4818): how far people on other
// machines and paired phones reach a machine's devices, desktop and browser (off, view or control each). The owner
// host enforces it and advertises live_access/1. A host older than that serializes no remoteLiveAccess key, and the
// remote settings stream forwards the owner's own settings JSON (goat2-host-ws ws/remote_settings.rs), so the key on
// a settings frame says up front whether that machine can apply the setting. A write the sending host answers
// remote_outdated is the backstop.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { HostSettings, LiveAccessMode, RemoteLiveAccess, RemoteLiveAccessPatch } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";

export const LIVE_ACCESS_SURFACES = ["devices", "desktop", "browser"] as const;
export type LiveAccessSurface = (typeof LIVE_ACCESS_SURFACES)[number];
/** In the host's order: off < view < control. */
export const LIVE_ACCESS_MODES: ReadonlyArray<LiveAccessMode> = ["off", "view", "control"];

export type ResolvedLiveAccess = Readonly<Record<LiveAccessSurface, LiveAccessMode>>;

/**
 * loading: a settings frame has not arrived yet; ready: the machine and this app's host both know the setting;
 * target_outdated: the chosen machine runs a GOAT 2 that cannot limit remote live access; home_outdated: the host this
 * app is connected to would drop the change on its way to another machine; all_environments: read only, since a
 * fan-out that reached some machines and not others (an older one answers remote_outdated) would leave access open
 * on those while the person believes it is lowered everywhere.
 */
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

/** The update_settings patch that sets one surface. */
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

/** Whether the host this app is connected to knows remoteLiveAccess (its own settings feed), without an effect. */
export function useHomeKnowsLiveAccess(client: SettingsWatchable | null): boolean | null {
  return useSyncExternalStore(
    subscriberFor(client),
    () => (client ? homeWatch.read(client, "remoteLiveAccess") : null),
    () => null,
  );
}

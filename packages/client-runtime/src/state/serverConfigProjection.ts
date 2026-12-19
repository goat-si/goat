import type { ServerConfig, ServerConfigStreamEvent } from "@goat2/contracts";
import { wireProviderCatalogs, withHeldProviderCatalogs } from "./serverProviderCatalog.ts";
import { applyProviderStatusChanges } from "@goat2/shared/providerStatusChanges";
import * as Equal from "effect/Equal";
import * as Option from "effect/Option";

export interface ServerConfigProjection {
  readonly config: ServerConfig;
  readonly latestEvent: ServerConfigStreamEvent;
  readonly source: "cache" | "live";
}

/**
 * Published themes and usage-limit sources are current machine state, so a
 * cache could restore a set the machine no longer reports.
 */
export function withoutEnvironmentThemes(config: ServerConfig): ServerConfig {
  if (config.environmentThemes === undefined && config.usageLimitSources === undefined) {
    return config;
  }
  const { environmentThemes: _themes, usageLimitSources: _sources, ...rest } = config;
  return rest;
}

/**
 * Provider pushes, reconnects, and settings writes resend unchanged data.
 * Reuse deep-equal objects so memoized UI can skip unchanged providers, models, and skills.
 * Allocates only when something differs: an unchanged value returns `previous` itself.
 */
export function reuseUnchanged<T>(previous: unknown, next: T): T {
  if (Object.is(previous, next)) return next;
  if (
    typeof previous !== "object" ||
    typeof next !== "object" ||
    previous === null ||
    next === null ||
    Array.isArray(previous) !== Array.isArray(next)
  ) {
    return next;
  }
  if (Array.isArray(next)) {
    const before = previous as ReadonlyArray<unknown>;
    let merged: Array<unknown> | undefined = before.length === next.length ? undefined : [];
    for (let index = 0; index < next.length; index += 1) {
      const reused = reuseUnchanged(before[index], next[index]);
      if (merged !== undefined) merged.push(reused);
      else if (reused !== before[index]) {
        merged = before.slice(0, index);
        merged.push(reused);
      }
    }
    return (merged === undefined ? previous : merged) as T;
  }
  // Decoded settings carry Durations, which are fresh instances on every push.
  if (Equal.isEqual(next)) return (Equal.equals(previous, next) ? previous : next) as T;
  if (Object.getPrototypeOf(next) !== Object.prototype) return next;
  const before = previous as Record<string, unknown>;
  const after = next as Record<string, unknown>;
  let afterKeys = 0;
  let merged: Record<string, unknown> | undefined;
  for (const key in after) {
    if (!Object.hasOwn(after, key)) continue;
    afterKeys += 1;
    const reused = reuseUnchanged(before[key], after[key]);
    if (merged !== undefined) {
      merged[key] = reused;
    } else if (reused !== before[key] || !Object.hasOwn(before, key)) {
      merged = {};
      // Keys before this one were unchanged: copy them in the order `next` has them.
      for (const earlier in after) {
        if (earlier === key) break;
        if (Object.hasOwn(after, earlier)) merged[earlier] = before[earlier];
      }
      merged[key] = reused;
    }
  }
  if (merged !== undefined) return merged as T;
  let beforeKeys = 0;
  for (const key in before) if (Object.hasOwn(before, key)) beforeKeys += 1;
  if (beforeKeys === afterKeys) return previous as T;
  // `next` dropped keys: every kept value is unchanged, so they are `previous`'s own.
  const shrunk: Record<string, unknown> = {};
  for (const key in after) if (Object.hasOwn(after, key)) shrunk[key] = before[key];
  return shrunk as T;
}

/**
 * When a provider was last checked. Every probe rewrites them although nothing the client shows changed; client
 * UI reads none of them, so a provider that differs only here keeps its previous object (and its stamps).
 */
export const PROVIDER_CHECK_STAMP_KEYS: ReadonlySet<string> = new Set(["checkedAt", "cliCheckedAt"]);

function differsOnlyInCheckStamps(previous: unknown, next: unknown): boolean {
  if (
    typeof previous !== "object" ||
    typeof next !== "object" ||
    previous === null ||
    next === null ||
    Array.isArray(previous) ||
    Array.isArray(next)
  ) {
    return false;
  }
  const before = previous as Record<string, unknown>;
  const after = next as Record<string, unknown>;
  for (const key in after) {
    if (!Object.hasOwn(after, key) || PROVIDER_CHECK_STAMP_KEYS.has(key)) continue;
    if (!Object.hasOwn(before, key) || before[key] !== after[key]) return false;
  }
  for (const key in before) {
    if (!Object.hasOwn(before, key) || PROVIDER_CHECK_STAMP_KEYS.has(key)) continue;
    if (!Object.hasOwn(after, key)) return false;
  }
  return true;
}

/**
 * `reuseUnchanged` for a provider list, where a provider whose only change is a check stamp
 * (`PROVIDER_CHECK_STAMP_KEYS`) also keeps its previous object. A list where nothing else changed returns
 * `previous` itself, so nothing downstream (UI, the SQLite cache) runs for a re-check.
 */
export function reuseUnchangedProviders<T>(previous: unknown, next: T): T {
  const reused = reuseUnchanged(previous, next);
  if (reused === previous || !Array.isArray(previous) || !Array.isArray(reused)) return reused;
  const before = previous as ReadonlyArray<unknown>;
  const after = reused as ReadonlyArray<unknown>;
  let merged: Array<unknown> | undefined = before.length === after.length ? undefined : [];
  for (let index = 0; index < after.length; index += 1) {
    const item =
      after[index] !== before[index] && differsOnlyInCheckStamps(before[index], after[index])
        ? before[index]
        : after[index];
    if (merged !== undefined) merged.push(item);
    else if (item !== before[index]) {
      merged = before.slice(0, index);
      merged.push(item);
    }
  }
  return (merged === undefined ? previous : merged) as T;
}

/**
 * A provider event whose list is unchanged (a re-check that only moved check stamps) returns the live projection
 * itself: the config state, its subscribers and the SQLite cache see no change at all.
 */
function withProviders(
  current: Option.Option<ServerConfigProjection>,
  event: ServerConfigStreamEvent,
  next: (projection: ServerConfigProjection) => ServerConfig["providers"],
): Option.Option<ServerConfigProjection> {
  if (Option.isNone(current)) return current;
  const projection = current.value;
  const providers = reuseUnchangedProviders(projection.config.providers, next(projection));
  if (providers === projection.config.providers && projection.source === "live") return current;
  return Option.some({
    config: providers === projection.config.providers ? projection.config : { ...projection.config, providers },
    latestEvent: event,
    source: "live",
  });
}

export function applyServerConfigProjection(
  current: Option.Option<ServerConfigProjection>,
  event: ServerConfigStreamEvent,
): Option.Option<ServerConfigProjection> {
  switch (event.type) {
    case "snapshot": {
      // Wire snapshots never contain published themes. Keep the previous set
      // until a capable server sends its authoritative theme event. A legacy
      // server cannot send a later removal, so a downgrade must clear the set.
      const capabilities = event.config.environment.capabilities;
      const carriedThemes =
        capabilities.environmentThemes === true && Option.isSome(current)
          ? current.value.config.environmentThemes
          : undefined;
      const carriedSources =
        capabilities.usageLimitSources === true && Option.isSome(current)
          ? current.value.config.usageLimitSources
          : undefined;
      // GOAT 2 hosts stream providers asynchronously via subscribe_providers after the initial
      // snapshot; hold the previous provider catalog across reconnect until providerStatuses arrives.
      const incomingProviders =
        capabilities.hostProviderEnablement === true &&
        Option.isSome(current) &&
        Array.isArray(event.config.providers) &&
        event.config.providers.length === 0 &&
        Array.isArray(current.value.config.providers) &&
        current.value.config.providers.length > 0
          ? current.value.config.providers
          : event.config.providers;
      const heldProviders = withHeldProviderCatalogs(
        Option.getOrUndefined(current)?.config.providers,
        incomingProviders,
      );
      const config: ServerConfig = {
        ...event.config,
        providers: Option.isSome(current)
          ? reuseUnchangedProviders(current.value.config.providers, heldProviders)
          : heldProviders,
        ...(carriedThemes === undefined ? {} : { environmentThemes: carriedThemes }),
        ...(carriedSources === undefined ? {} : { usageLimitSources: carriedSources }),
      };
      return Option.some({
        // Every reconnect re-sends the whole config, usually unchanged apart from timestamps.
        config: Option.isSome(current) ? reuseUnchanged(current.value.config, config) : config,
        latestEvent: event,
        source: "live" as const,
      });
    }
    case "keybindingsUpdated":
      return Option.map(current, (projection) => ({
        config: {
          ...projection.config,
          keybindings: event.payload.keybindings,
          issues: event.payload.issues,
        },
        latestEvent: event,
        source: "live",
      }));
    case "providerStatuses":
      return withProviders(current, event, (projection) =>
        withHeldProviderCatalogs(projection.config.providers, event.payload.providers),
      );
    case "providerStatusChanges":
      return withProviders(current, event, (projection) =>
        withHeldProviderCatalogs(
          projection.config.providers,
          applyProviderStatusChanges(wireProviderCatalogs(projection.config.providers), event.payload),
        ),
      );
    case "settingsUpdated":
      return Option.map(current, (projection) => {
        const settings = reuseUnchanged(projection.config.settings, event.payload.settings);
        return {
          config:
            settings === projection.config.settings
              ? projection.config
              : { ...projection.config, settings },
          latestEvent: event,
          source: "live",
        };
      });
    case "environmentThemesUpdated":
      return Option.map(current, (projection) => ({
        config: {
          ...projection.config,
          environmentThemes: event.payload.themes,
        },
        latestEvent: event,
        source: "live",
      }));
    case "usageLimitSourcesUpdated":
      return Option.map(current, (projection) => ({
        config: {
          ...projection.config,
          usageLimitSources: event.payload.sources.length > 0 ? event.payload.sources : undefined,
        },
        latestEvent: event,
        source: "live",
      }));
  }
}

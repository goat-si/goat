import type { MobileHostAppearance } from "../lib/hostAppearance";
import {
  defaultHotShellKvStore,
  registerHotShellStoreResetHook,
  type HotShellKvStore,
} from "./hot-shell-store";

export const HOST_APPEARANCE_CACHE_KEY = "goat.host-appearance-cache.v1";
const HOST_APPEARANCE_CACHE_SCHEMA_VERSION = 1 as const;
const MAX_CACHED_ENVIRONMENTS = 20;

export interface HostAppearanceCacheSnapshot {
  readonly schemaVersion: typeof HOST_APPEARANCE_CACHE_SCHEMA_VERSION;
  readonly lastActiveEnvironmentId: string | null;
  readonly byEnvironment: Readonly<Record<string, MobileHostAppearance>>;
  readonly syncHostTheme?: boolean;
}

const EMPTY_SNAPSHOT: HostAppearanceCacheSnapshot = {
  schemaVersion: HOST_APPEARANCE_CACHE_SCHEMA_VERSION,
  lastActiveEnvironmentId: null,
  byEnvironment: {},
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function readStringMap(value: unknown): Readonly<Record<string, string>> | null {
  if (!isRecord(value)) return null;
  const out: Record<string, string> = {};
  for (const [key, entry] of Object.entries(value)) {
    if (typeof entry === "string") out[key] = entry;
  }
  return out;
}

function readBooleanMap(value: unknown): Readonly<Record<string, boolean>> | undefined {
  if (!isRecord(value)) return undefined;
  const out: Record<string, boolean> = {};
  let hasEntry = false;
  for (const [key, entry] of Object.entries(value)) {
    if (typeof entry === "boolean") {
      out[key] = entry;
      hasEntry = true;
    }
  }
  return hasEntry ? out : undefined;
}

/**
 * Produces a safe, persistent subset of host appearance (environmentTheme + layout), always
 * stripping transient `themeReview` countdown state. Returns null when the host has neither an
 * active custom environmentTheme nor any layout override.
 */
export function stripTransientHostAppearance(
  settings: MobileHostAppearance | null | undefined,
): MobileHostAppearance | null {
  if (!settings || !isRecord(settings)) return null;

  const themeId = typeof settings.themeId === "string" ? settings.themeId : undefined;

  let environmentTheme: MobileHostAppearance["environmentTheme"] | undefined;
  const rawTheme = settings.environmentTheme;
  if (
    isRecord(rawTheme) &&
    typeof rawTheme.id === "string" &&
    rawTheme.id.length > 0 &&
    typeof rawTheme.label === "string" &&
    typeof rawTheme.appearance === "string"
  ) {
    const colors = readStringMap(rawTheme.colors);
    if (colors !== null) {
      let variants: NonNullable<MobileHostAppearance["environmentTheme"]>["variants"] | undefined;
      if (isRecord(rawTheme.variants)) {
        const light = readStringMap(rawTheme.variants.light);
        const dark = readStringMap(rawTheme.variants.dark);
        if (light !== null || dark !== null) {
          variants = {
            ...(light !== null ? { light } : {}),
            ...(dark !== null ? { dark } : {}),
          };
        }
      }
      environmentTheme = {
        id: rawTheme.id,
        label: rawTheme.label,
        appearance: rawTheme.appearance,
        colors,
        ...(variants !== undefined ? { variants } : {}),
      };
    }
  }

  let layout: MobileHostAppearance["layout"] | undefined;
  const rawLayout = settings.layout;
  if (isRecord(rawLayout)) {
    const composerStyle =
      typeof rawLayout.composerStyle === "string" ? rawLayout.composerStyle : undefined;
    const cornerRadius =
      typeof rawLayout.cornerRadius === "string" ? rawLayout.cornerRadius : undefined;
    const toolbarDensity =
      typeof rawLayout.toolbarDensity === "string" ? rawLayout.toolbarDensity : undefined;
    const toolbarVisibility = readBooleanMap(rawLayout.toolbarVisibility);
    if (
      composerStyle !== undefined ||
      cornerRadius !== undefined ||
      toolbarDensity !== undefined ||
      toolbarVisibility !== undefined
    ) {
      layout = {
        ...(composerStyle !== undefined ? { composerStyle } : {}),
        ...(cornerRadius !== undefined ? { cornerRadius } : {}),
        ...(toolbarDensity !== undefined ? { toolbarDensity } : {}),
        ...(toolbarVisibility !== undefined ? { toolbarVisibility } : {}),
      };
    }
  }

  const hasActiveTheme =
    environmentTheme !== undefined && themeId !== undefined && themeId === environmentTheme.id;
  if (!hasActiveTheme && layout === undefined) return null;

  return {
    ...(hasActiveTheme ? { themeId, environmentTheme } : {}),
    ...(layout !== undefined ? { layout } : {}),
  };
}

function parseSnapshot(raw: string | null): HostAppearanceCacheSnapshot {
  if (raw === null || raw.trim().length === 0) return EMPTY_SNAPSHOT;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return EMPTY_SNAPSHOT;
  }
  if (!isRecord(parsed) || parsed.schemaVersion !== HOST_APPEARANCE_CACHE_SCHEMA_VERSION) {
    return EMPTY_SNAPSHOT;
  }
  const lastActiveEnvironmentId =
    typeof parsed.lastActiveEnvironmentId === "string" &&
    parsed.lastActiveEnvironmentId.length > 0
      ? parsed.lastActiveEnvironmentId
      : null;
  const byEnvironment: Record<string, MobileHostAppearance> = {};
  if (isRecord(parsed.byEnvironment)) {
    for (const [envId, value] of Object.entries(parsed.byEnvironment)) {
      if (envId.length === 0) continue;
      const stripped = stripTransientHostAppearance(value as MobileHostAppearance);
      if (stripped !== null) byEnvironment[envId] = stripped;
    }
  }
  const syncHostTheme =
    typeof parsed.syncHostTheme === "boolean" ? parsed.syncHostTheme : undefined;
  return {
    schemaVersion: HOST_APPEARANCE_CACHE_SCHEMA_VERSION,
    lastActiveEnvironmentId,
    byEnvironment,
    ...(syncHostTheme !== undefined ? { syncHostTheme } : {}),
  };
}

let cachedSnapshot: HostAppearanceCacheSnapshot | null = null;
let lastSerialized: string | null = null;

registerHotShellStoreResetHook(() => {
  cachedSnapshot = null;
  lastSerialized = null;
});

function readSnapshotSync(kv: HotShellKvStore = defaultHotShellKvStore): HostAppearanceCacheSnapshot {
  if (kv === defaultHotShellKvStore && cachedSnapshot !== null) return cachedSnapshot;
  try {
    const raw = kv.getStringSync(HOST_APPEARANCE_CACHE_KEY);
    const parsed = parseSnapshot(raw);
    if (kv === defaultHotShellKvStore) {
      cachedSnapshot = parsed;
      lastSerialized = raw;
    }
    return parsed;
  } catch {
    return EMPTY_SNAPSHOT;
  }
}

async function persistSnapshotAsync(
  next: HostAppearanceCacheSnapshot,
  kv: HotShellKvStore = defaultHotShellKvStore,
): Promise<void> {
  const serialized = JSON.stringify(next);
  if (kv === defaultHotShellKvStore) {
    cachedSnapshot = next;
    if (serialized === lastSerialized) return;
    lastSerialized = serialized;
  }
  try {
    if (kv.flushBatchAsync !== undefined) {
      await kv.flushBatchAsync([[HOST_APPEARANCE_CACHE_KEY, serialized]]);
    } else {
      kv.setStringSync(HOST_APPEARANCE_CACHE_KEY, serialized);
    }
  } catch {
    // Best-effort cache write; live session state remains authoritative.
  }
}

function capEnvironments(
  entries: Readonly<Record<string, MobileHostAppearance>>,
): Readonly<Record<string, MobileHostAppearance>> {
  const pairs = Object.entries(entries);
  if (pairs.length <= MAX_CACHED_ENVIRONMENTS) return entries;
  return Object.fromEntries(pairs.slice(pairs.length - MAX_CACHED_ENVIRONMENTS));
}

/**
 * Synchronously reads the cached host appearance (0 awaits) for Frame-0 hydration and
 * disconnect/reconnect retention. When `environmentId` is provided, reads only that machine's
 * cached appearance (returning null if that machine has no custom theme). When omitted or null,
 * reads the last active machine's cached appearance.
 */
export function readCachedHostAppearanceSync(
  environmentId?: string | null,
  kv: HotShellKvStore = defaultHotShellKvStore,
): MobileHostAppearance | null {
  const snapshot = readSnapshotSync(kv);
  const targetId =
    environmentId === undefined || environmentId === null
      ? snapshot.lastActiveEnvironmentId
      : environmentId;
  if (targetId === null || targetId.length === 0) return null;
  return snapshot.byEnvironment[targetId] ?? null;
}

/** Synchronously reads the Frame-0 mirror of `Preferences.syncHostTheme` (defaults to true). */
export function readCachedSyncHostThemeSync(
  kv: HotShellKvStore = defaultHotShellKvStore,
): boolean {
  return readSnapshotSync(kv).syncHostTheme !== false;
}

/** Updates (or clears) a machine's cached host appearance without blocking the JS thread. */
export async function writeCachedHostAppearanceAsync(
  environmentId: string,
  settings: MobileHostAppearance | null,
  kv: HotShellKvStore = defaultHotShellKvStore,
): Promise<void> {
  if (environmentId.length === 0) return;
  const current = readSnapshotSync(kv);
  const stripped = stripTransientHostAppearance(settings);
  const nextByEnv: Record<string, MobileHostAppearance> = { ...current.byEnvironment };
  if (stripped === null) {
    delete nextByEnv[environmentId];
  } else {
    // Re-insert so the most recently updated machine stays at the end for LRU capping.
    delete nextByEnv[environmentId];
    nextByEnv[environmentId] = stripped;
  }
  const next: HostAppearanceCacheSnapshot = {
    schemaVersion: HOST_APPEARANCE_CACHE_SCHEMA_VERSION,
    lastActiveEnvironmentId: current.lastActiveEnvironmentId ?? environmentId,
    byEnvironment: capEnvironments(nextByEnv),
    ...(current.syncHostTheme !== undefined ? { syncHostTheme: current.syncHostTheme } : {}),
  };
  await persistSnapshotAsync(next, kv);
}

/** Records the focused machine so next cold launch hydrates that machine's cached appearance. */
export async function writeLastActiveHostAppearanceEnvironmentAsync(
  environmentId: string,
  kv: HotShellKvStore = defaultHotShellKvStore,
): Promise<void> {
  if (environmentId.length === 0) return;
  const current = readSnapshotSync(kv);
  if (current.lastActiveEnvironmentId === environmentId) return;
  const next: HostAppearanceCacheSnapshot = {
    ...current,
    lastActiveEnvironmentId: environmentId,
  };
  await persistSnapshotAsync(next, kv);
}

/** Persists the synchronous Frame-0 mirror of `Preferences.syncHostTheme`. */
export async function writeCachedSyncHostThemeAsync(
  enabled: boolean,
  kv: HotShellKvStore = defaultHotShellKvStore,
): Promise<void> {
  const current = readSnapshotSync(kv);
  if ((current.syncHostTheme !== false) === enabled && current.syncHostTheme === enabled) return;
  const next: HostAppearanceCacheSnapshot = {
    ...current,
    syncHostTheme: enabled,
  };
  await persistSnapshotAsync(next, kv);
}

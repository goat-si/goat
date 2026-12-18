import { normalizeThemeId } from "@goat2/shared/themePalettes";

import { MOBILE_THEME_IDS, type MobileThemeId, type MobileThemeMode } from "../lib/mobileTheme";
import {
  defaultHotShellKvStore,
  registerHotShellStoreResetHook,
  type HotShellKvStore,
} from "./hot-shell-store";
import type { Preferences } from "./mobile-preferences";

export const BOOT_PREFERENCES_CACHE_KEY = "goat.boot-preferences.v1";
const BOOT_PREFERENCES_SCHEMA_VERSION = 1 as const;

export interface BootPreferencesMirror {
  readonly themeId?: MobileThemeId;
  readonly lightThemeId?: MobileThemeId;
  readonly darkThemeId?: MobileThemeId;
  readonly themeMode?: MobileThemeMode;
  readonly baseFontSize?: number;
  readonly terminalFontSize?: number | null;
  readonly markdownFontSize?: number;
  readonly codeFontSize?: number | null;
  readonly codeWordBreak?: boolean;
  readonly mathRenderingEnabled?: boolean;
  readonly syncHostTheme?: boolean;
  readonly language?: string;
}

const BOOT_PREFERENCE_KEYS: ReadonlyArray<keyof BootPreferencesMirror> = [
  "themeId",
  "lightThemeId",
  "darkThemeId",
  "themeMode",
  "baseFontSize",
  "terminalFontSize",
  "markdownFontSize",
  "codeFontSize",
  "codeWordBreak",
  "mathRenderingEnabled",
  "syncHostTheme",
  "language",
];

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseThemeId(value: unknown): MobileThemeId | undefined {
  if (typeof value !== "string") return undefined;
  const normalized = normalizeThemeId(value);
  return (MOBILE_THEME_IDS as readonly string[]).includes(normalized)
    ? (normalized as MobileThemeId)
    : undefined;
}

function sanitizeBootMirror(raw: Record<string, unknown>): BootPreferencesMirror {
  const out: {
    themeId?: MobileThemeId;
    lightThemeId?: MobileThemeId;
    darkThemeId?: MobileThemeId;
    themeMode?: MobileThemeMode;
    baseFontSize?: number;
    terminalFontSize?: number | null;
    markdownFontSize?: number;
    codeFontSize?: number | null;
    codeWordBreak?: boolean;
    mathRenderingEnabled?: boolean;
    syncHostTheme?: boolean;
    language?: string;
  } = {};

  const themeId = parseThemeId(raw.themeId);
  if (themeId !== undefined) out.themeId = themeId;
  const lightThemeId = parseThemeId(raw.lightThemeId);
  if (lightThemeId !== undefined) out.lightThemeId = lightThemeId;
  const darkThemeId = parseThemeId(raw.darkThemeId);
  if (darkThemeId !== undefined) out.darkThemeId = darkThemeId;

  if (raw.themeMode === "system" || raw.themeMode === "light" || raw.themeMode === "dark") {
    out.themeMode = raw.themeMode;
  }
  if (typeof raw.baseFontSize === "number" && Number.isFinite(raw.baseFontSize)) {
    out.baseFontSize = raw.baseFontSize;
  }
  if (
    raw.terminalFontSize === null ||
    (typeof raw.terminalFontSize === "number" && Number.isFinite(raw.terminalFontSize))
  ) {
    out.terminalFontSize = raw.terminalFontSize;
  }
  if (typeof raw.markdownFontSize === "number" && Number.isFinite(raw.markdownFontSize)) {
    out.markdownFontSize = raw.markdownFontSize;
  }
  if (
    raw.codeFontSize === null ||
    (typeof raw.codeFontSize === "number" && Number.isFinite(raw.codeFontSize))
  ) {
    out.codeFontSize = raw.codeFontSize;
  }
  if (typeof raw.codeWordBreak === "boolean") out.codeWordBreak = raw.codeWordBreak;
  if (typeof raw.mathRenderingEnabled === "boolean") {
    out.mathRenderingEnabled = raw.mathRenderingEnabled;
  }
  if (typeof raw.syncHostTheme === "boolean") out.syncHostTheme = raw.syncHostTheme;
  if (typeof raw.language === "string") out.language = raw.language;

  return out;
}

export function extractBootPreferencesMirror(
  preferences: Partial<Preferences>,
): BootPreferencesMirror {
  return sanitizeBootMirror(preferences as Record<string, unknown>);
}

export function hasBootPreferencePatch(patch: Partial<Preferences>): boolean {
  for (const key of BOOT_PREFERENCE_KEYS) {
    if (key in patch) return true;
  }
  return false;
}

function parseEnvelope(raw: string | null): BootPreferencesMirror | null {
  if (raw === null || raw.trim().length === 0) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (
    !isRecord(parsed) ||
    parsed.schemaVersion !== BOOT_PREFERENCES_SCHEMA_VERSION ||
    !isRecord(parsed.preferences)
  ) {
    return null;
  }
  return sanitizeBootMirror(parsed.preferences);
}

let cachedMirror: BootPreferencesMirror | null | undefined = undefined;
let lastPersistedSerialized: string | null = null;
let storeEpoch = 0;
let defaultWriteChain: Promise<void> = Promise.resolve();

registerHotShellStoreResetHook(() => {
  storeEpoch += 1;
  cachedMirror = undefined;
  lastPersistedSerialized = null;
  defaultWriteChain = Promise.resolve();
});

/**
 * Synchronously reads boot-critical appearance/theme/locale preferences from hot-shell-store
 * (0 awaits) so Frame-0 renders the saved theme and locale without blocking on Runtime.layer.
 * Returns null only when no mirror has been recorded yet (fresh install / pre-upgrade boot).
 */
export function readBootPreferencesMirrorSync(
  kv: HotShellKvStore = defaultHotShellKvStore,
): BootPreferencesMirror | null {
  if (kv === defaultHotShellKvStore && cachedMirror !== undefined) return cachedMirror;
  try {
    const raw = kv.getStringSync(BOOT_PREFERENCES_CACHE_KEY);
    const parsed = parseEnvelope(raw);
    if (kv === defaultHotShellKvStore) {
      cachedMirror = parsed;
      lastPersistedSerialized = raw;
    }
    return parsed;
  } catch {
    return null;
  }
}

async function flushMirror(
  serialized: string,
  kv: HotShellKvStore,
  isDefault: boolean,
  writeEpoch: number,
): Promise<void> {
  if (isDefault && writeEpoch !== storeEpoch) return;
  if (isDefault && serialized === lastPersistedSerialized) return;
  try {
    if (kv.flushBatchAsync !== undefined) {
      await kv.flushBatchAsync([[BOOT_PREFERENCES_CACHE_KEY, serialized]]);
    } else {
      kv.setStringSync(BOOT_PREFERENCES_CACHE_KEY, serialized);
    }
    if (isDefault && writeEpoch === storeEpoch) {
      lastPersistedSerialized = serialized;
    }
  } catch {
    // Best-effort Frame-0 mirror; MobilePreferencesStore remains authoritative and later writes retry.
  }
}

function enqueueDefaultPersist(
  computeNext: () => BootPreferencesMirror,
  kv: HotShellKvStore,
): Promise<void> {
  const isDefault = kv === defaultHotShellKvStore;
  const next = computeNext();
  const serialized = JSON.stringify({
    schemaVersion: BOOT_PREFERENCES_SCHEMA_VERSION,
    preferences: next,
  });
  if (!isDefault) {
    return flushMirror(serialized, kv, false, storeEpoch);
  }
  const writeEpoch = storeEpoch;
  cachedMirror = next;
  const run = () => flushMirror(serialized, kv, true, writeEpoch);
  defaultWriteChain = defaultWriteChain.then(run, run);
  return defaultWriteChain;
}

/** Replaces the synchronous boot mirror with the boot-critical subset of `preferences`. */
export async function writeBootPreferencesMirrorAsync(
  preferences: Partial<Preferences>,
  kv: HotShellKvStore = defaultHotShellKvStore,
): Promise<void> {
  await enqueueDefaultPersist(() => extractBootPreferencesMirror(preferences), kv);
}

/** Merges a partial preference update into the synchronous boot mirror if it touches boot keys. */
export async function writeBootPreferencesMirrorPatchAsync(
  patch: Partial<Preferences>,
  kv: HotShellKvStore = defaultHotShellKvStore,
): Promise<void> {
  if (!hasBootPreferencePatch(patch)) return;
  await enqueueDefaultPersist(() => {
    const current = readBootPreferencesMirrorSync(kv) ?? {};
    return extractBootPreferencesMirror({ ...current, ...patch });
  }, kv);
}

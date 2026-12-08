export interface AsyncKeyValueStore {
  readonly getItem: (key: string) => Promise<string | null>;
  readonly setItem: (key: string, value: string) => Promise<void>;
  readonly removeItem: (key: string) => Promise<void>;
}

const MISSING_KEYCHAIN_ENTITLEMENT_PATTERN =
  /(?:^|[^\d])-34018(?:$|[^\d])|errSecMissingEntitlement|required entitlement is not present/i;

/**
 * Recognizes the iOS Simulator unsigned/unentitled Keychain failure (`errSecMissingEntitlement`,
 * OSStatus `-34018`). Real Keychain errors (locked device, user canceled, corruption, etc.) must
 * NOT match so callers keep failing closed on hardware.
 */
export function isMissingKeychainEntitlementError(error: unknown): boolean {
  const seen = new Set<unknown>();
  let current: unknown = error;
  for (let depth = 0; depth < 6 && current !== null && current !== undefined; depth += 1) {
    if (seen.has(current)) break;
    seen.add(current);
    if (typeof current === "string") {
      if (MISSING_KEYCHAIN_ENTITLEMENT_PATTERN.test(current)) return true;
      break;
    }
    if (typeof current !== "object") break;
    const record = current as {
      readonly code?: unknown;
      readonly message?: unknown;
      readonly cause?: unknown;
    };
    if (
      record.code === -34018 ||
      (typeof record.code === "string" && record.code.trim() === "-34018")
    ) {
      return true;
    }
    if (typeof record.message === "string" && MISSING_KEYCHAIN_ENTITLEMENT_PATTERN.test(record.message)) {
      return true;
    }
    if (current instanceof Error && MISSING_KEYCHAIN_ENTITLEMENT_PATTERN.test(String(current))) {
      return true;
    }
    current = record.cause;
  }
  return false;
}

let cachedIsIosSimulator: boolean | undefined;

/**
 * Strictly `true` only on an iOS Simulator (`Device.isDevice === false` on iOS or iPadOS).
 * Lazily imported so Node unit tests that never mock `expo-device` are unaffected and physical
 * iOS devices always return `false`. Reads expo-device only: a dynamic `import("react-native")`
 * makes Metro read every react-native export, and the deprecated PushNotificationIOS getter throws
 * (`new NativeEventEmitter()` without its native module), which killed the Release simulator app.
 */
export async function isIosSimulatorAsync(): Promise<boolean> {
  if (cachedIsIosSimulator !== undefined) return cachedIsIosSimulator;
  try {
    const Device = await import("expo-device");
    cachedIsIosSimulator =
      Device.isDevice === false && (Device.osName === "iOS" || Device.osName === "iPadOS");
  } catch {
    cachedIsIosSimulator = false;
  }
  return cachedIsIosSimulator;
}

export interface SimulatorKeychainFallbackOptions {
  readonly isIosSimulator?: () => Promise<boolean>;
  readonly onFallback?: () => void;
}

/**
 * Wraps an async Keychain store so unsigned iOS Simulator builds that fail with `-34018`
 * (`A required entitlement is not present`) degrade cleanly to a process-scoped in-memory map
 * instead of triggering startup Alert cascades or throwing on every preference write.
 * Physical devices and all non-entitlement errors are rethrown untouched.
 */
export function withSimulatorKeychainFallback(
  store: AsyncKeyValueStore,
  options?: SimulatorKeychainFallbackOptions,
): AsyncKeyValueStore {
  const checkSimulator = options?.isIosSimulator ?? isIosSimulatorAsync;
  const memory = new Map<string, string>();
  let fallbackActive = false;
  let warned = false;

  const activateFallback = async (error: unknown): Promise<boolean> => {
    if (!isMissingKeychainEntitlementError(error)) return false;
    if (!(await checkSimulator())) return false;
    fallbackActive = true;
    if (!warned) {
      warned = true;
      if (options?.onFallback) {
        options.onFallback();
      } else {
        console.warn(
          "[mobile-secure-storage] iOS Simulator lacks Keychain entitlement (-34018); using in-memory fallback for this simulator session.",
        );
      }
    }
    return true;
  };

  return {
    async getItem(key: string): Promise<string | null> {
      if (fallbackActive) return memory.get(key) ?? null;
      try {
        return await store.getItem(key);
      } catch (error) {
        if (await activateFallback(error)) {
          return memory.get(key) ?? null;
        }
        throw error;
      }
    },
    async setItem(key: string, value: string): Promise<void> {
      if (fallbackActive) {
        memory.set(key, value);
        return;
      }
      try {
        await store.setItem(key, value);
      } catch (error) {
        if (await activateFallback(error)) {
          memory.set(key, value);
          return;
        }
        throw error;
      }
    },
    async removeItem(key: string): Promise<void> {
      if (fallbackActive) {
        memory.delete(key);
        return;
      }
      try {
        await store.removeItem(key);
      } catch (error) {
        if (await activateFallback(error)) {
          memory.delete(key);
          return;
        }
        throw error;
      }
    },
  };
}

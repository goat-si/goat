import { loadDevice } from "../native/lazyNativeModules";

export interface AsyncKeyValueStore {
  readonly getItem: (key: string) => Promise<string | null>;
  readonly setItem: (key: string, value: string) => Promise<void>;
  readonly removeItem: (key: string) => Promise<void>;
}

const MISSING_KEYCHAIN_ENTITLEMENT_PATTERN =
  /(?:^|[^\d])-34018(?:$|[^\d])|errSecMissingEntitlement|required entitlement (?:is not|isn['’]t) present/i;

const NOTIFICATIONS_KEYCHAIN_ERROR_PREFIX =
  "[expo-notifications] Error reading persisted server registration info:";

const NOTIFICATIONS_KEYCHAIN_CODE_PATTERN = /ERR_NOTIFICATIONS_KEYCHAIN_ACCESS/i;

function isNotificationsKeychainEntitlementError(value: unknown): boolean {
  if (isMissingKeychainEntitlementError(value)) return true;
  if (typeof value === "string") {
    return NOTIFICATIONS_KEYCHAIN_CODE_PATTERN.test(value);
  }
  if (value !== null && typeof value === "object") {
    const record = value as { readonly code?: unknown; readonly message?: unknown };
    if (typeof record.code === "string" && NOTIFICATIONS_KEYCHAIN_CODE_PATTERN.test(record.code)) {
      return true;
    }
    if (
      typeof record.message === "string" &&
      NOTIFICATIONS_KEYCHAIN_CODE_PATTERN.test(record.message)
    ) {
      return true;
    }
  }
  return false;
}

/**
 * Matches only `expo-notifications`'s import-time `getRegistrationInfoAsync()` failure caused by
 * missing Keychain entitlements (`-34018`) on unsigned iOS Simulator builds.
 */
export function isSimulatorNotificationsKeychainErrorArgs(
  args: ReadonlyArray<unknown>,
): boolean {
  const first = args[0];
  if (typeof first !== "string" || !first.includes(NOTIFICATIONS_KEYCHAIN_ERROR_PREFIX)) {
    return false;
  }
  if (isNotificationsKeychainEntitlementError(first)) return true;
  return args.slice(1).some(isNotificationsKeychainEntitlementError);
}

/**
 * Downgrades only the unsigned iOS Simulator `expo-notifications` Keychain `-34018` startup log
 * from `console.error` to `console.warn` so Release Hermes simulator sessions do not emit a
 * false `com.facebook.react.log` Error while every other error passes through unchanged.
 */
export function installSimulatorNotificationsConsoleFilter(
  target: Pick<Console, "error" | "warn"> = console,
): () => void {
  const originalError = target.error;
  const originalWarn = target.warn;
  const wrappedError: Console["error"] = (...args) => {
    if (isSimulatorNotificationsKeychainErrorArgs(args)) {
      originalWarn.apply(target, args);
      return;
    }
    originalError.apply(target, args);
  };
  target.error = wrappedError;
  return () => {
    if (target.error === wrappedError) {
      target.error = originalError;
    }
  };
}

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
    const Device = await loadDevice();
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

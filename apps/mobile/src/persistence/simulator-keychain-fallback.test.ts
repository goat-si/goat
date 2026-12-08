import { describe, expect, it, vi } from "vite-plus/test";
import {
  installSimulatorNotificationsConsoleFilter,
  isMissingKeychainEntitlementError,
  isSimulatorNotificationsKeychainErrorArgs,
  withSimulatorKeychainFallback,
  type AsyncKeyValueStore,
} from "./simulator-keychain-fallback";

const SIMULATOR_ENTITLEMENT_ERROR = new Error(
  "Calling the 'getValueWithKeyAsync' function has failed -> Caused by: Keychain access failed: A required entitlement is not present (-34018)",
);

function failingStore(error: unknown): AsyncKeyValueStore {
  return {
    getItem: vi.fn(async () => {
      throw error;
    }),
    setItem: vi.fn(async () => {
      throw error;
    }),
    removeItem: vi.fn(async () => {
      throw error;
    }),
  };
}

describe("simulator keychain entitlement fallback (GMOB-01)", () => {
  it("detects -34018 and missing-entitlement errors across error shapes and cause chains", () => {
    expect(isMissingKeychainEntitlementError(SIMULATOR_ENTITLEMENT_ERROR)).toBe(true);
    expect(
      isMissingKeychainEntitlementError(new Error("A required entitlement is not present")),
    ).toBe(true);
    expect(
      isMissingKeychainEntitlementError(
        new Error(
          "Calling the 'getValueWithKeyAsync' function has failed -> Caused by: Keychain access failed: A required entitlement isn't present.",
        ),
      ),
    ).toBe(true);
    expect(
      isMissingKeychainEntitlementError(new Error("A required entitlement isn’t present.")),
    ).toBe(true);
    expect(isMissingKeychainEntitlementError({ code: "-34018", message: "Keychain failure" })).toBe(
      true,
    );
    expect(isMissingKeychainEntitlementError({ code: -34018, message: "Keychain failure" })).toBe(
      true,
    );
    expect(
      isMissingKeychainEntitlementError(
        new Error("Wrapper", { cause: new Error("errSecMissingEntitlement") }),
      ),
    ).toBe(true);

    // Non-entitlement errors must never match.
    expect(isMissingKeychainEntitlementError(new Error("Secure storage unavailable"))).toBe(false);
    expect(isMissingKeychainEntitlementError(new Error("User canceled authentication"))).toBe(
      false,
    );
    expect(
      isMissingKeychainEntitlementError(new Error("The specified item isn't present in the keychain")),
    ).toBe(false);
    expect(isMissingKeychainEntitlementError(new Error("Keychain item isn’t present"))).toBe(false);
    expect(isMissingKeychainEntitlementError(null)).toBe(false);
  });

  it("falls back on iOS 26/27 Simulator phrasing without -34018 and still fails closed on hardware", async () => {
    const ios26Error = new Error(
      "Calling the 'getValueWithKeyAsync' function has failed -> Caused by: Keychain access failed: A required entitlement isn't present.",
    );
    const simStore = withSimulatorKeychainFallback(failingStore(ios26Error), {
      isIosSimulator: async () => true,
      onFallback: vi.fn(),
    });
    await expect(simStore.getItem("memory-undo-queue")).resolves.toBeNull();
    await expect(simStore.setItem("memory-undo-queue", "ok")).resolves.toBeUndefined();
    await expect(simStore.getItem("memory-undo-queue")).resolves.toBe("ok");

    const deviceStore = withSimulatorKeychainFallback(failingStore(ios26Error), {
      isIosSimulator: async () => false,
    });
    await expect(deviceStore.getItem("memory-undo-queue")).rejects.toThrow(
      "A required entitlement isn't present",
    );
  });

  it("falls back to in-memory storage on iOS Simulator when Keychain returns -34018", async () => {
    const nativeStore = failingStore(SIMULATOR_ENTITLEMENT_ERROR);
    const onFallback = vi.fn();
    const store = withSimulatorKeychainFallback(nativeStore, {
      isIosSimulator: async () => true,
      onFallback,
    });

    await expect(store.getItem("goat.preferences.fallback")).resolves.toBeNull();
    await expect(store.setItem("goat.preferences.fallback", '{"theme":"light"}')).resolves.toBeUndefined();
    await expect(store.getItem("goat.preferences.fallback")).resolves.toBe('{"theme":"light"}');
    await expect(store.removeItem("goat.preferences.fallback")).resolves.toBeUndefined();
    await expect(store.getItem("goat.preferences.fallback")).resolves.toBeNull();

    // Only warns once and stops hitting the broken native bridge for the rest of the simulator launch.
    expect(onFallback).toHaveBeenCalledTimes(1);
    expect(nativeStore.getItem).toHaveBeenCalledTimes(1);
    expect(nativeStore.setItem).not.toHaveBeenCalled();
    expect(nativeStore.removeItem).not.toHaveBeenCalled();
  });

  it("never falls back on physical hardware even if an entitlement error occurs", async () => {
    const nativeStore = failingStore(SIMULATOR_ENTITLEMENT_ERROR);
    const onFallback = vi.fn();
    const store = withSimulatorKeychainFallback(nativeStore, {
      isIosSimulator: async () => false,
      onFallback,
    });

    await expect(store.getItem("goat.preferences.fallback")).rejects.toThrow(
      "A required entitlement is not present",
    );
    await expect(store.setItem("goat.preferences.fallback", "v")).rejects.toThrow(
      "A required entitlement is not present",
    );
    await expect(store.removeItem("goat.preferences.fallback")).rejects.toThrow(
      "A required entitlement is not present",
    );
    expect(onFallback).not.toHaveBeenCalled();
  });

  it("rethrows non-entitlement Keychain errors even on iOS Simulator", async () => {
    const genericError = new Error("Keychain item could not be read: device locked");
    const nativeStore = failingStore(genericError);
    const isIosSimulator = vi.fn(async () => true);
    const store = withSimulatorKeychainFallback(nativeStore, { isIosSimulator });

    await expect(store.getItem("memory-undo-queue")).rejects.toThrow(genericError);
    expect(isIosSimulator).not.toHaveBeenCalled();
  });

  it("downgrades only the unsigned iOS Simulator expo-notifications -34018 startup error to warn", () => {
    const notificationsKeychainError = Object.assign(
      new Error(
        "Calling the 'getRegistrationInfoAsync' function has failed\n→ Caused by: Keychain access failed: A required entitlement is not present.",
      ),
      { code: "-34018" },
    );

    expect(
      isSimulatorNotificationsKeychainErrorArgs([
        "[expo-notifications] Error reading persisted server registration info: ",
        notificationsKeychainError,
      ]),
    ).toBe(true);
    expect(
      isSimulatorNotificationsKeychainErrorArgs([
        "[expo-notifications] Error reading persisted server registration info: ",
        new Error(
          "Calling the 'getRegistrationInfoAsync' function has failed\n→ Caused by: Keychain access failed: A required entitlement isn't present.",
        ),
      ]),
    ).toBe(true);
    expect(
      isSimulatorNotificationsKeychainErrorArgs([
        "[expo-notifications] Error reading persisted server registration info: ",
        { code: "ERR_NOTIFICATIONS_KEYCHAIN_ACCESS", message: "Keychain failure" },
      ]),
    ).toBe(true);
    expect(
      isSimulatorNotificationsKeychainErrorArgs([
        "[expo-notifications] Error reading persisted server registration info: ",
        new Error("Unexpected SQLite corruption"),
      ]),
    ).toBe(false);
    expect(
      isSimulatorNotificationsKeychainErrorArgs([
        "Unrelated error",
        notificationsKeychainError,
      ]),
    ).toBe(false);

    const originalError = vi.fn();
    const originalWarn = vi.fn();
    const fakeConsole = { error: originalError, warn: originalWarn };

    const restore = installSimulatorNotificationsConsoleFilter(fakeConsole);

    fakeConsole.error(
      "[expo-notifications] Error reading persisted server registration info: ",
      notificationsKeychainError,
    );
    expect(originalError).not.toHaveBeenCalled();
    expect(originalWarn).toHaveBeenCalledTimes(1);

    const realError = new Error("Real runtime failure");
    fakeConsole.error("Unhandled render error", realError);
    expect(originalError).toHaveBeenCalledTimes(1);
    expect(originalError).toHaveBeenCalledWith("Unhandled render error", realError);
    expect(originalWarn).toHaveBeenCalledTimes(1);

    restore();
    fakeConsole.error(
      "[expo-notifications] Error reading persisted server registration info: ",
      notificationsKeychainError,
    );
    expect(originalError).toHaveBeenCalledTimes(2);
  });
});

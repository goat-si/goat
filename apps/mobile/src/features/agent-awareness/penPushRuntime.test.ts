import { describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  getPermissionsAsync: vi.fn(async () => ({ granted: false, status: "undetermined", canAskAgain: true })),
  requestPermissionsAsync: vi.fn(async () => ({ granted: true, status: "granted", canAskAgain: true })),
  getDevicePushTokenAsync: vi.fn(async () => ({ type: "android", data: "fcm-token" })),
  registerPushDevice: vi.fn(async (_options: Record<string, unknown>) => ({ deviceId: "d", statusCode: 201, registered: true, registeredAtMs: 1 })),
  unregisterPushDevice: vi.fn(async (_options: Record<string, unknown>) => undefined),
  store: new Map<string, string>(),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "android", Version: 34 },
  AppState: { addEventListener: vi.fn(() => ({ remove: vi.fn() })) },
}));
vi.mock("expo-notifications", () => ({
  getPermissionsAsync: mocks.getPermissionsAsync,
  requestPermissionsAsync: mocks.requestPermissionsAsync,
  getDevicePushTokenAsync: mocks.getDevicePushTokenAsync,
  addPushTokenListener: vi.fn(() => ({ remove: vi.fn() })),
}));
vi.mock("expo-constants", () => ({ default: { expoConfig: { extra: {} } } }));
vi.mock("expo-crypto", () => ({
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
  digestStringAsync: vi.fn(async (_algorithm: string, text: string) => "digest-" + text.length),
}));
vi.mock("../../persistence/imperative", () => ({ loadOrCreateAgentAwarenessDeviceId: vi.fn(async () => "device-1") }));
vi.mock("../../persistence/namespaced-secure-store", () => ({
  secureStore: {
    getItem: async (key: string) => mocks.store.get(key) ?? null,
    setItem: async (key: string, value: string) => void mocks.store.set(key, value),
  },
  nativeSecretStore: { getItemAsync: vi.fn(async () => "K".repeat(43)) },
}));
vi.mock("./registrationPayload", () => ({ resolveApsEnvironment: () => "production" }));
// Push runs on the pairing group's Rust service (GoatPenRs.Pairing; Rust only since mobile Pen L3-A).
const pairing = vi.hoisted(() => ({
  version: () => 1,
  registerPushDevice: (options: Record<string, unknown>) => mocks.registerPushDevice(options),
  unregisterPushDevice: (options: Record<string, unknown>) => mocks.unregisterPushDevice(options),
}));
vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) => (name === "GoatPenRs" ? { Pairing: pairing } : null),
}));

import { penServicesLaunch } from "../../lib/penServicesSwitch";
import { notePenPushTarget, notePushChannelsReady } from "./penPushRuntime";

penServicesLaunch({ native: () => ({ Pairing: pairing }), isForeground: () => true });

describe("Pen push runtime on Android", () => {
  it("reads the token or asks for permission only after the push channels exist, even before the hook mounts", async () => {
    const entitlement = "eyJhbGciOiJFZERTQSJ9.eyJhY2NvdW50SWQiOiJhY2N0In0.c2ln";
    const registering = notePenPushTarget("env-1", "ref-a", { baseUrl: "https://push.example.test", accountId: "acct", entitlement });
    for (let i = 0; i < 20; i++) await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(mocks.requestPermissionsAsync).not.toHaveBeenCalled();
    expect(mocks.getDevicePushTokenAsync).not.toHaveBeenCalled();

    let created!: (ok: boolean) => void;
    notePushChannelsReady(new Promise<boolean>((resolve) => (created = resolve)));
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(mocks.requestPermissionsAsync).not.toHaveBeenCalled();

    created(true);
    await registering;
    expect(mocks.requestPermissionsAsync).toHaveBeenCalledTimes(1);
    expect(mocks.registerPushDevice).toHaveBeenCalledWith(
      expect.objectContaining({ platform: "android", pushToken: "fcm-token", environment: "production", entitlement }),
    );
    expect([...mocks.store.values()].join("")).not.toContain("fcm-token");
    expect([...mocks.store.values()].join("")).not.toContain(entitlement);
  });
});

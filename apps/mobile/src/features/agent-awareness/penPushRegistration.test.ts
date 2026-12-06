import { describe, expect, it, vi } from "vite-plus/test";

import { createPenPushRegistrar, type PenPushRegistrarDeps } from "./penPushRegistration";

const TOKEN = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";
const KEY_A = "K".repeat(43);
const KEY_B = "L".repeat(43);
const PUSH = { baseUrl: "https://push.example.test", accountId: "acct_1" };

function harness(overrides: Partial<PenPushRegistrarDeps> = {}) {
  let stored: string | null = null;
  let token: string | null = TOKEN;
  const native = {
    registerPushDevice: vi.fn(async (options: { deviceId: string }) => ({
      deviceId: options.deviceId,
      statusCode: 201,
      registered: true,
      registeredAtMs: 1,
    })),
    unregisterPushDevice: vi.fn(async () => undefined),
  };
  const warn = vi.fn();
  const keys: Record<string, string> = { "ref-a": KEY_A, "ref-b": KEY_B };
  const storage = {
    read: vi.fn(async () => stored),
    write: vi.fn(async (value: string) => {
      stored = value;
    }),
  };
  const deps: PenPushRegistrarDeps = {
    loadNative: async () => native,
    loadNoiseKey: async (ref) => keys[ref] ?? null,
    readPushToken: async () => (token === null ? null : { platform: "ios", token }),
    deviceId: async () => "device-1",
    environment: () => "sandbox",
    digest: async (text) => "sha:" + [...text].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7).toString(16),
    storage,
    configTarget: () => null,
    warn,
    ...overrides,
  };
  return {
    native,
    warn,
    keys,
    storage,
    deps,
    stored: () => stored,
    setToken: (next: string | null) => {
      token = next;
    },
    make: () => createPenPushRegistrar(deps),
  };
}

describe("Pen push registrar", () => {
  it("registers the native token with the environment's push target and persists only a fingerprint", async () => {
    const h = harness();
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);
    expect(h.native.registerPushDevice).toHaveBeenCalledWith({
      noiseKey: KEY_A,
      baseUrl: "https://push.example.test",
      accountId: "acct_1",
      deviceId: "device-1",
      platform: "ios",
      pushToken: TOKEN,
      environment: "sandbox",
    });
    expect(h.stored()).not.toBeNull();
    expect(h.stored()).not.toContain(TOKEN);
    expect(h.stored()).not.toContain(KEY_A);
  });

  it("does not re-register on foreground resume or cold start when nothing changed", async () => {
    const h = harness();
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    await registrar.sync();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    await h.make().sync();
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);
  });

  it("re-registers when the native token is refreshed", async () => {
    const h = harness();
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    await registrar.sync("fresh-token");
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(2);
    expect(h.native.registerPushDevice.mock.calls[1]?.[0]).toMatchObject({ pushToken: "fresh-token" });
  });

  it("registers once per push account even when several machines share it", async () => {
    const h = harness();
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-2", { phoneKeyRef: "ref-b", push: PUSH });
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    const calls = h.native.registerPushDevice.mock.calls.map((call) => call[0]);
    // The second machine of the same account switches the signing key to the first environment's, once.
    expect(calls.at(-1)).toMatchObject({ noiseKey: KEY_A });
    await registrar.sync();
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(calls.length);
  });

  it("unregisters when the last machine of an account is unpaired, and not before", async () => {
    const h = harness();
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    await registrar.setEnvironmentTarget("env-2", { phoneKeyRef: "ref-b", push: PUSH });
    await registrar.forgetEnvironment("env-2");
    expect(h.native.unregisterPushDevice).not.toHaveBeenCalled();
    await registrar.forgetEnvironment("env-1");
    expect(h.native.unregisterPushDevice).toHaveBeenCalledWith({
      noiseKey: KEY_A,
      baseUrl: "https://push.example.test",
      accountId: "acct_1",
      deviceId: "device-1",
    });
    h.native.registerPushDevice.mockClear();
    await h.make().sync();
    expect(h.native.registerPushDevice).not.toHaveBeenCalled();
  });

  it("unregisters the old account when a machine stops advertising push", async () => {
    const h = harness();
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: null });
    expect(h.native.unregisterPushDevice).toHaveBeenCalledTimes(1);
  });

  it("falls back to the app config target when the host advertises none", async () => {
    const h = harness({ configTarget: () => ({ baseUrl: "https://config.example.test", accountId: "acct_cfg" }) });
    await h.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: null });
    expect(h.native.registerPushDevice).toHaveBeenCalledWith(
      expect.objectContaining({ baseUrl: "https://config.example.test", accountId: "acct_cfg" }),
    );
  });

  it("is a clean no-op without a push target, a token, a key or the native module", async () => {
    const none = harness();
    await none.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: null });
    expect(none.native.registerPushDevice).not.toHaveBeenCalled();

    const noToken = harness();
    noToken.setToken(null);
    await noToken.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    expect(noToken.native.registerPushDevice).not.toHaveBeenCalled();

    const noKey = harness();
    await noKey.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-missing", push: PUSH });
    expect(noKey.native.registerPushDevice).not.toHaveBeenCalled();

    const noNative = harness({ loadNative: async () => null });
    await expect(
      noNative.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH }),
    ).resolves.toBeUndefined();
    await expect(noNative.make().forgetEnvironment("env-1")).resolves.toBeUndefined();
  });

  it("keeps a stale registration whose key is missing and removes it once the key is back", async () => {
    const h = harness();
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    delete h.keys["ref-a"];
    await registrar.forgetEnvironment("env-1");
    expect(h.native.unregisterPushDevice).not.toHaveBeenCalled();
    expect(h.stored()).toContain("acct_1");
    h.keys["ref-a"] = KEY_A;
    await h.make().sync();
    expect(h.native.unregisterPushDevice).toHaveBeenCalledTimes(1);
    expect(h.stored()).not.toContain("acct_1");
  });

  it("retries a failed registration on the next sync and never logs the push token", async () => {
    const h = harness();
    h.native.registerPushDevice.mockRejectedValueOnce(new Error("mobile: push register answered 500: token " + TOKEN));
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    expect(h.warn).toHaveBeenCalled();
    expect(JSON.stringify(h.warn.mock.calls)).not.toContain(TOKEN);
    await registrar.sync();
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(2);
  });

  it("keeps working when storage is damaged", async () => {
    const h = harness();
    await h.storage.write("{not json");
    await h.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);
  });

  it("serializes overlapping syncs so one change registers once", async () => {
    const h = harness();
    const registrar = h.make();
    await Promise.all([
      registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH }),
      registrar.sync(),
      registrar.sync(),
    ]);
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);
  });
});

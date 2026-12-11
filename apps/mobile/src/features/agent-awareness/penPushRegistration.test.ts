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
      entitlement: "",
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
      entitlement: "",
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

  describe("relay entitlement", () => {
    const ENT = "eyJhbGciOiJFZERTQSJ9.eyJhY2NvdW50SWQiOiJhY2N0XzEifQ.c2ln";
    const ENT_2 = "eyJhbGciOiJFZERTQSJ9.eyJhY2NvdW50SWQiOiJhY2N0XzEiLCJqdGkiOiIyIn0.c2ln";
    const denied = (entitlement: string) => (options: { deviceId: string; entitlement?: string }) =>
      options.entitlement === entitlement
        ? Promise.resolve({ deviceId: options.deviceId, statusCode: 201, registered: true, registeredAtMs: 1 })
        : Promise.reject(Object.assign(new Error("mobile: push register answered 401: relay entitlement required " + (options.entitlement ?? "")), { code: "ERR_PEN_PUSH" }));

    it("sends the machine's entitlement on register and unregister and never stores it", async () => {
      const h = harness();
      const registrar = h.make();
      await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH, entitlement: ENT });
      expect(h.native.registerPushDevice).toHaveBeenCalledWith(expect.objectContaining({ entitlement: ENT }));
      expect(h.stored()).not.toContain(ENT);
      await registrar.forgetEnvironment("env-1");
      expect(h.native.unregisterPushDevice).toHaveBeenCalledWith(expect.objectContaining({ entitlement: ENT }));
      expect(JSON.stringify(h.storage.write.mock.calls)).not.toContain(ENT);
    });

    it("does not re-register when only the entitlement is refreshed", async () => {
      const h = harness();
      const registrar = h.make();
      await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH, entitlement: ENT });
      await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH, entitlement: ENT_2 });
      await registrar.sync();
      expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);
    });

    it("retries a registration refused for a missing entitlement once one arrives, without a loop or a leak", async () => {
      const h = harness();
      h.native.registerPushDevice.mockImplementation(denied(ENT));
      const registrar = h.make();
      await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
      expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);
      expect(h.native.registerPushDevice).toHaveBeenLastCalledWith(expect.objectContaining({ entitlement: "" }));
      expect(h.stored() ?? "").not.toContain("fingerprint");
      expect(h.warn).toHaveBeenCalledWith("Pen push registration failed", { code: "ERR_PEN_PUSH", status: 401 });
      // A refused registration waits for the next event; nothing retries on its own.
      await new Promise((resolve) => setTimeout(resolve, 10));
      expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);

      h.native.registerPushDevice.mockImplementation(denied(ENT_2));
      await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH, entitlement: ENT });
      expect(h.native.registerPushDevice).toHaveBeenCalledTimes(2);
      expect(JSON.stringify(h.warn.mock.calls)).not.toContain(ENT);

      await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH, entitlement: ENT_2 });
      expect(h.native.registerPushDevice).toHaveBeenCalledTimes(3);
      expect(h.native.registerPushDevice).toHaveBeenLastCalledWith(expect.objectContaining({ entitlement: ENT_2 }));
      expect(h.stored()).toContain("fingerprint");
      expect(h.stored()).not.toContain(ENT_2);
    });

    it("keeps the last entitlement for a machine that reconnects without one", async () => {
      const h = harness();
      const registrar = h.make();
      await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH, entitlement: ENT });
      h.native.registerPushDevice.mockClear();
      await registrar.sync("fresh-token");
      expect(h.native.registerPushDevice).toHaveBeenCalledWith(expect.objectContaining({ entitlement: ENT }));
    });

    it("signs with a machine that holds an entitlement when the first machine of the account has none (cold start)", async () => {
      const h = harness();
      await h.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
      h.native.registerPushDevice.mockImplementation(denied(ENT_2));
      // After a restart only the second machine has reconnected and handed over an entitlement for its key.
      const restarted = h.make();
      await restarted.setEnvironmentTarget("env-2", { phoneKeyRef: "ref-b", push: PUSH, entitlement: ENT_2 });
      expect(h.native.registerPushDevice).toHaveBeenLastCalledWith(expect.objectContaining({ noiseKey: KEY_B, entitlement: ENT_2 }));
      expect(h.stored()).toContain("ref-b");
    });
  });
});

describe("whether a machine pushes to this phone", () => {
  it("is true only once the machine's push account holds this phone's registration", async () => {
    const h = harness();
    const registrar = h.make();
    expect(await registrar.pushesTo("env-1")).toBe(false);
    h.setToken(null);
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    expect(await registrar.pushesTo("env-1")).toBe(false);
    h.setToken(TOKEN);
    await registrar.sync();
    expect(await registrar.pushesTo("env-1")).toBe(true);
    await registrar.setEnvironmentTarget("env-2", { phoneKeyRef: "ref-b", push: null });
    expect(await registrar.pushesTo("env-2")).toBe(false);
  });

  it("never counts a stored registration this run has not confirmed with the current token", async () => {
    const h = harness();
    await h.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    // Next launch: the token changed and the gateway refuses the new one; the old record is still stored.
    const next = h.make();
    h.setToken("f".repeat(64));
    h.native.registerPushDevice.mockRejectedValueOnce(new Error("gateway answered 503"));
    await next.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    expect(await next.pushesTo("env-1")).toBe(false);
    // The phone cannot read a token at all: nothing is confirmed.
    h.setToken(null);
    await next.sync();
    expect(await next.pushesTo("env-1")).toBe(false);
  });

  it("counts a stored registration on an ordinary cold start with the same token, without sending anything", async () => {
    const h = harness();
    await h.make().setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    // Next launch, same token: nothing is sent, and the phone leaves background alerts to the push. When the relay
    // misses this phone, the computer sends the alert to the socket again (viaPush false).
    const next = h.make();
    await next.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: PUSH });
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);
    expect(await next.pushesTo("env-1")).toBe(true);
  });

  it("never counts the app's fallback push account for a machine that advertises no push of its own", async () => {
    const h = harness({ configTarget: () => PUSH });
    const registrar = h.make();
    await registrar.setEnvironmentTarget("env-1", { phoneKeyRef: "ref-a", push: null });
    expect(h.native.registerPushDevice).toHaveBeenCalledTimes(1);
    expect(await registrar.pushesTo("env-1")).toBe(false);
  });
});

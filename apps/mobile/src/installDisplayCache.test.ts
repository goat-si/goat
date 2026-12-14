import { AtomRegistry, Atom } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";
import { displayStore } from "./persistence/pairedDisplayCache";

const phone = vi.hoisted(() => ({ key: "one", refused: false, allowed: true }));
vi.mock("./persistence/hot-shell-store", async (original) => {
  const real = await original<typeof import("./persistence/hot-shell-store")>();
  return { ...real, defaultHotShellKvStore: real.createMemoryKvBackend() };
});
vi.mock("./persistence/namespaced-secure-store", () => ({
  secureStore: {},
  nativeSecretStore: {},
}));
vi.mock("./connection/penMachines", () => ({
  penMachineRecords: () => ({
    read: async () => ({
      nodeId: "node",
      phoneKeyRef: phone.key,
      noisePub: "host",
      environmentId: "env",
      pairedAt: 30,
      refusedAt: phone.refused ? 99 : undefined,
    }),
  }),
}));
vi.mock("./connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      catalogValueAtom: Atom.make({
        isReady: true,
        entries: new Map([
          [
            "env",
            {
              enabled: true,
              target: {
                _tag: "Goat2PenConnectionTarget",
                nodeId: "node",
                phoneKeyRef: "one",
                noisePub: "host",
              },
            },
          ],
        ]),
      }),
    },
  };
});
vi.mock("expo-crypto", () => ({
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
  digestStringAsync: async (_algorithm: string, value: string) => String(value.length),
}));
import { installDisplayCache } from "./installDisplayCache";

it("keeps local caches across a temporary account detach, and retires them on replacement", () => {
  const registry = AtomRegistry.make();
  const accountAtom = Atom.make<string | null>("a");
  const clear = vi.fn();
  const stop = installDisplayCache(registry, {
    accountAtom, scopes: async () => [],
    store: { lease: () => ({}), isCurrent: () => true },
  }, Atom.family(() => Atom.make(false)), clear);
  try {
    registry.set(accountAtom, null);
    registry.set(accountAtom, "a");
    expect(clear).not.toHaveBeenCalled();
    registry.set(accountAtom, null);
    registry.set(accountAtom, "b");
    expect(clear).toHaveBeenCalledWith("env");
  } finally {
    stop();
    registry.dispose();
  }
});

it("recognizes a Pen pairing without bearer auth and rejects a refused or replaced key", async () => {
  const registry = AtomRegistry.make();
  const stop = installDisplayCache(
    registry,
    {
      accountAtom: Atom.make(null),
      scopes: async () => phone.allowed ? ["verified-pairing"] : [],
      store: { lease: () => ({}), isCurrent: () => true },
    },
    Atom.family(() => Atom.make(false)),
  );
  try {
    expect(await displayStore!.scopes("env", true)).toHaveLength(1);
    phone.allowed = false;
    expect(await displayStore!.scopes("env", true)).toEqual([]);
    phone.allowed = true;
    phone.refused = true;
    expect(await displayStore!.scopes("env", false)).toEqual([]);
    phone.refused = false;
    phone.key = "replacement";
    expect(await displayStore!.scopes("env", false)).toEqual([]);
  } finally {
    stop();
    registry.dispose();
  }
});

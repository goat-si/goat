import type { Atom, AtomRegistry } from "effect/reactivity";
import { EnvironmentId } from "@goat2/contracts";
import { environmentCatalog } from "./connection/catalog";
import { defaultHotShellKvStore } from "./persistence/hot-shell-store";
import { loadCrypto } from "./native/lazyNativeModules";
import { resumeCacheBlocked } from "./connection/resumeCacheRetirement";
import { penMachineRecords } from "./connection/penMachines";
import { secureStore } from "./persistence/namespaced-secure-store";
import {
  nativeSecretStore,
  WHEN_UNLOCKED_THIS_DEVICE_ONLY,
} from "./persistence/namespaced-secure-store";
import {
  clearDisplayData,
  installDisplayStore,
  invalidateDisplayReaders,
} from "./persistence/pairedDisplayCache";

const KEY = "goat.mobile.display.key.v1";
async function openKey() {
  const { AESEncryptionKey } = await loadCrypto();
  const stored = await nativeSecretStore.getItemAsync(KEY);
  if (stored) return AESEncryptionKey.import(stored, "base64");
  const key = await AESEncryptionKey.generate();
  await nativeSecretStore.setItemAsync(KEY, await key.encoded("base64"), {
    keychainAccessible: WHEN_UNLOCKED_THIS_DEVICE_ONLY,
  });
  return key;
}
let keyPromise: ReturnType<typeof openKey> | undefined;
const dataKey = () =>
  (keyPromise ??= openKey().catch((error) => {
    keyPromise = undefined;
    throw error;
  }));

export function installDisplayCache<L>(
  registry: AtomRegistry.AtomRegistry,
  pairing: {
    accountAtom: Atom.Atom<string | null>;
    store: { lease(id: EnvironmentId): L; isCurrent(lease: L): boolean };
    scopes(
      registry: AtomRegistry.AtomRegistry,
      id: EnvironmentId,
      live: boolean,
    ): Promise<readonly string[]>;
  },
  connectionRefusedAtom: (id: EnvironmentId) => Atom.Atom<boolean>,
  clearResume?: (id: EnvironmentId) => void,
) {
  const stop = installDisplayStore({
    kv: defaultHotShellKvStore,
    now: Date.now,
    invalidate(id) {
      if (id !== undefined) clearResume?.(EnvironmentId.make(id));
      else
        for (const key of registry.get(environmentCatalog.catalogValueAtom).entries.keys())
          clearResume?.(key);
    },
    async scopes(machine, live) {
      const id = EnvironmentId.make(machine);
      const entry = registry.get(environmentCatalog.catalogValueAtom).entries.get(id);
      const account = registry.get(pairing.accountAtom);
      const lease = pairing.store.lease(id);
      if (!entry?.enabled || registry.get(connectionRefusedAtom(id))) return [];
      let scopes: readonly string[];
      const target = entry.target;
      if (target._tag === "Goat2PenConnectionTarget") {
        const machine = await penMachineRecords(secureStore).read(target.nodeId);
        if (
          !machine ||
          machine.environmentId !== id ||
          machine.refusedAt !== undefined ||
          machine.phoneKeyRef !== target.phoneKeyRef ||
          machine.noisePub !== target.noisePub
        )
          return [];
        scopes = [
          JSON.stringify([
            id,
            machine.nodeId,
            machine.noisePub,
            machine.phoneKeyRef,
            machine.pairedAt,
          ]),
        ];
      } else {
        scopes = await pairing.scopes(registry, id, live);
      }
      if (
        registry.get(environmentCatalog.catalogValueAtom).entries.get(id) !== entry ||
        registry.get(pairing.accountAtom) !== account ||
        !pairing.store.isCurrent(lease) ||
        registry.get(connectionRefusedAtom(id))
      )
        return [];
      const crypto = await loadCrypto();
      return Promise.all(
        scopes.map((scope) =>
          crypto.digestStringAsync(
            crypto.CryptoDigestAlgorithm.SHA256,
            JSON.stringify([account, scope]),
          ),
        ),
      );
    },
    async seal(value) {
      const { aesEncryptAsync } = await loadCrypto();
      const sealed = await aesEncryptAsync(new TextEncoder().encode(value), await dataKey());
      return sealed.combined("base64");
    },
    async open(raw) {
      const { aesDecryptAsync, AESSealedData } = await loadCrypto();
      const bytes = await aesDecryptAsync(AESSealedData.fromCombined(raw), await dataKey());
      return new TextDecoder().decode(bytes);
    },
  });
  let previousAccount = registry.get(pairing.accountAtom);
  const stopAccount = registry.subscribe(pairing.accountAtom, (account) => {
    const previous = previousAccount;
    previousAccount = account;
    // Initial sign-in may be restoration of the same account. Only its own sealed rows can match.
    if (previous !== null && previous !== account) clearDisplayData();
    else if (account !== previous) invalidateDisplayReaders();
  });
  const watched = new Map<string, { identity: string; dispose: () => void }>();
  const stopCatalog = registry.subscribe(
    environmentCatalog.catalogValueAtom,
    (catalog) => {
      if (!catalog.isReady) return;
      const identity = (id: EnvironmentId) => {
        const entry = catalog.entries.get(id);
        const target = entry?.target;
        return JSON.stringify(
          target?._tag === "Goat2PenConnectionTarget"
            ? [target._tag, target.nodeId, target.noisePub, target.phoneKeyRef]
            : [target?._tag, target && "connectionId" in target ? target.connectionId : null],
        );
      };
      for (const [id, previous] of watched) {
        if (previous.identity === identity(EnvironmentId.make(id))) continue;
        previous.dispose();
        watched.delete(id);
        clearDisplayData(id);
      }
      for (const id of catalog.entries.keys()) {
        if (!watched.has(id) && resumeCacheBlocked(id)) clearResume?.(id);
        if (!watched.has(id))
          watched.set(id, {
            identity: identity(id),
            dispose: registry.subscribe(
              connectionRefusedAtom(id),
              (refused) => {
                if (refused) clearDisplayData(id);
              },
              { immediate: true },
            ),
          });
      }
    },
    { immediate: true },
  );
  return () => {
    stopAccount();
    stopCatalog();
    for (const watcher of watched.values()) watcher.dispose();
    stop();
  };
}

import { sha256HexUtf8 } from "@goat2/client";
import {
  connectionRoutes,
  CredentialStore,
  credentialConnectionId,
  RELAY_ROUTE_ID,
  type Goat2PenConnectionTarget,
} from "@goat2/client-runtime/connection";
import { TokenStore } from "@goat2/client-runtime/authorization";
import { managedRelaySessionAtom } from "@goat2/client-runtime/relay";
import { createRuntimeCommand } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import { LEGACY_CONNECT_ROUTE_KIND } from "@goat2/contracts/legacyT3Names";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { CryptoDigestAlgorithm, digestStringAsync } from "expo-crypto";
import { Atom, type AtomRegistry } from "effect/reactivity";
import { AppState, Platform } from "react-native";
import {
  attachForegroundResumeAppState,
  foregroundResumeCoordinator,
} from "../../state/foreground-resume-coordinator";

import { environmentCatalog } from "../../connection/catalog";
import { penMachineRecords, subscribePenMachineRecords } from "../../connection/penMachines";
import { connectionAtomRuntime } from "../../connection/runtime";
import { runtime } from "../../lib/runtime";
import {
  botSummaryCloudAccountKey,
  botSummaryGlobalPurgeKey,
  botSummaryLocalId,
  botSummaryPurgeKey,
  MobileDatabase,
} from "../../persistence/mobile-database";
import {
  nativeSecretStore,
  secureStore,
  subscribeNativeSecretChange,
} from "../../persistence/namespaced-secure-store";
import { environmentSession } from "../../state/session";
import { createKeptSummaryStore, type KeptKind } from "./keptSummaryStore";

// Separate projection keys keep the shared cache readable by older mobile clients.
const cacheKind = "shell";
const summaryKey = (kind: KeptKind, scope: string) => `goat-bot-summary:${kind}:${scope}`;
const database = <A>(use: (db: MobileDatabase["Service"]) => Effect.Effect<A, unknown>) =>
  runtime.runPromise(Effect.flatMap(MobileDatabase, use));
const invalidationKey = (id: EnvironmentId | null) =>
  id === null
    ? botSummaryGlobalPurgeKey
    : `${botSummaryPurgeKey}.${Array.from(new TextEncoder().encode(id), (byte) =>
        byte.toString(16).padStart(2, "0"),
      ).join("")}`;

const openStore = () =>
  createKeptSummaryStore(
    {
      read: (id, kind, scope) =>
        database((db) =>
          Effect.map(db.loadCache(id, cacheKind, summaryKey(kind, scope)), Option.getOrNull),
        ),
      write: (id, kind, payload, scope) =>
        database((db) => db.saveCache(id, cacheKind, summaryKey(kind, scope), 2, payload)),
      remove: (id, kind, scope) =>
        database((db) => db.removeCache(id, cacheKind, summaryKey(kind, scope))),
      markPurge: (id) =>
        database((db) =>
          db.saveCache(
            id ?? botSummaryLocalId,
            cacheKind,
            id === null ? botSummaryGlobalPurgeKey : botSummaryPurgeKey,
            1,
            "null",
          ),
        ),
      deleteSummaries: (id) => database((db) => db.deleteBotSummaryCache(id)),
      sweep: (expiredBefore) => database((db) => db.sweepBotSummaryCache(expiredBefore)),
    },
    {
      mark: (id) => secureStore.setItem(invalidationKey(id), "1"),
      has: async (id) => (await secureStore.getItem(invalidationKey(id))) !== null,
      clear: (id) => secureStore.removeItem(invalidationKey(id)),
    },
  );

const accountAtom = Atom.map(managedRelaySessionAtom, (session) => session?.accountId ?? null);
const fingerprint = (value: string) => digestStringAsync(CryptoDigestAlgorithm.SHA256, value);

// Pen has no HTTP authorization. Bind its route to both peers and its storage scope
// to the current keychain item, including when an account reuses the same key name.
const penRoute = (target: Goat2PenConnectionTarget) =>
  sha256HexUtf8(
    JSON.stringify([
      target.environmentId,
      "pen",
      target.nodeId,
      target.noisePub,
      target.phoneKeyRef,
    ]),
  );

async function penScope(target: Goat2PenConnectionTarget): Promise<string | null> {
  const records = penMachineRecords(secureStore);
  // Issue every identity read in one parallel wave so a disconnect never triggers
  // a late lookup of a replacement route or its new phone key, and cold start avoids
  // three sequential keychain roundtrips.
  const [machine, key, ids] = await Promise.all([
    records.read(target.nodeId),
    nativeSecretStore.getItemAsync(target.phoneKeyRef),
    records.ids(),
  ]);
  if (
    !machine ||
    !key ||
    machine.refusedAt !== undefined ||
    machine.environmentId !== target.environmentId ||
    machine.noisePub !== target.noisePub ||
    machine.phoneKeyRef !== target.phoneKeyRef ||
    !ids.includes(target.nodeId)
  )
    return null;
  const route = penRoute(target);
  const proof = await fingerprint(JSON.stringify([route, machine.pairedAt, key]));
  return route + "." + proof;
}

// Compare a restored scope synchronously on route changes. No credentials enter React state.
// The asynchronous scopes check still verifies the pairing against secure storage.
const pairingAtom = Atom.family((id: EnvironmentId) =>
  Atom.make((get) => {
    const prepared = Option.getOrNull(get(environmentSession.preparedConnectionValueAtom(id)));
    if (prepared === null) return null;
    if (prepared.target?._tag === "Goat2PenConnectionTarget") return penRoute(prepared.target);
    const auth = prepared.httpAuthorization;
    if (auth?._tag === "Bearer") return sha256HexUtf8(JSON.stringify([id, "bearer", auth.token]));
    const account = get(accountAtom);
    if (auth?._tag === "Dpop")
      return account === null ? "" : sha256HexUtf8(JSON.stringify([id, "relay", account]));
    return "";
  }),
);

const resolveScopes = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile.keptBotSummary.pairingScopes",
  execute: Effect.fn("MobileKeptBotSummary.pairingScopes")(function* (
    input: { readonly id: EnvironmentId; readonly live: boolean },
    registry: AtomRegistry.AtomRegistry,
  ) {
    const entries = registry.get(environmentCatalog.catalogValueAtom).entries;
    const entry = entries.get(input.id);
    if (!entry?.enabled) return [];
    const relayAccount = registry.get(managedRelaySessionAtom)?.accountId;
    const prepared = input.live
      ? Option.getOrNull(registry.get(environmentSession.preparedConnectionValueAtom(input.id)))
      : null;
    const credentials = yield* CredentialStore.ConnectionCredentialStore;
    const pairingFingerprint = (kind: string, secret: string) =>
      Effect.promise(() => fingerprint(JSON.stringify([input.id, kind, secret])));

    const penTargets: Array<Goat2PenConnectionTarget> = [];
    const bearerSourceIds: Array<string> = [];
    let hasRelayRoute = false;
    for (const route of connectionRoutes(entry)) {
      const target = route.target;
      if (target._tag === "Goat2PenConnectionTarget") {
        if (target.environmentId !== input.id) continue;
        if (
          input.live &&
          (prepared?.target?._tag !== "Goat2PenConnectionTarget" ||
            penRoute(prepared.target) !== penRoute(target))
        )
          continue;
        penTargets.push(target);
        continue;
      }
      const profile = Option.getOrNull(route.profile);
      if (route.target._tag === "RelayConnectionTarget") {
        hasRelayRoute = true;
        continue;
      }
      if (profile === null) continue;
      let sourceId = profile.connectionId;
      let bearer = profile._tag === "BearerConnectionProfile" ? profile : null;
      if (profile._tag === "HubProxyConnectionProfile") {
        if (profile.hubConnectionId === RELAY_ROUTE_ID) {
          hasRelayRoute = true;
          continue;
        }
        const hub = entries.get(profile.hubEnvironmentId);
        const source =
          hub &&
          connectionRoutes(hub).find(
            (candidate) =>
              Option.getOrNull(candidate.profile)?.connectionId === profile.hubConnectionId,
          );
        const hubProfile = source && Option.getOrNull(source.profile);
        if (hubProfile?._tag !== "BearerConnectionProfile") continue;
        bearer = hubProfile;
        sourceId = profile.hubConnectionId;
      }
      if (bearer?.authorization === LEGACY_CONNECT_ROUTE_KIND) {
        hasRelayRoute = true;
        continue;
      }
      bearerSourceIds.push(sourceId);
    }
    const [rawPenScopes, rawCredentials] = yield* Effect.all(
      [
        Effect.forEach(penTargets, (target) => Effect.promise(() => penScope(target)), {
          concurrency: "unbounded",
        }),
        Effect.forEach(
          bearerSourceIds,
          (sourceId) => credentials.get(credentialConnectionId(sourceId)),
          { concurrency: "unbounded" },
        ),
      ],
      { concurrency: "unbounded" },
    );
    const penScopes = rawPenScopes.filter((scope): scope is string => scope !== null);
    const secrets = new Set<string>();
    for (const credential of rawCredentials) {
      if (Option.isSome(credential)) secrets.add(credential.value.token);
    }
    if (
      registry.get(environmentCatalog.catalogValueAtom).entries.get(input.id) !== entry ||
      registry.get(managedRelaySessionAtom)?.accountId !== relayAccount
    )
      return [];
    if (input.live) {
      const current = Option.getOrNull(
        registry.get(environmentSession.preparedConnectionValueAtom(input.id)),
      );
      if (prepared !== current) return [];
      if (prepared?.target?._tag === "Goat2PenConnectionTarget") return penScopes;
      const auth = prepared?.httpAuthorization;
      if (auth?._tag === "Bearer" && secrets.has(auth.token))
        return [yield* pairingFingerprint("bearer", auth.token)];
      if (auth?._tag !== "Dpop" || !hasRelayRoute || !relayAccount) return [];
      const tokens = yield* TokenStore.RemoteDpopAccessTokenStore;
      const token = Option.getOrNull(
        yield* tokens.get(auth.hubProxyOwner?.environmentId ?? input.id),
      );
      return token?.accountId === relayAccount && token.accessToken === auth.accessToken
        ? [yield* pairingFingerprint("relay", relayAccount)]
        : [];
    }
    const scopes = yield* Effect.forEach(secrets, (secret) => pairingFingerprint("bearer", secret));
    if (hasRelayRoute && relayAccount)
      scopes.push(yield* pairingFingerprint("relay", relayAccount));
    return [...penScopes, ...scopes];
  }),
});

// Keychain writes can revoke a pairing without replacing the catalog entry. Follow
// every authorized Pen route, including an alternate behind a preferred LAN path.
function followPairings(
  registry: AtomRegistry.AtomRegistry,
  invalidate: (id: EnvironmentId) => void,
) {
  let release: Array<() => void> = [];
  const stop = registry.subscribe(
    environmentCatalog.catalogValueAtom,
    (catalog) => {
      for (const dispose of release) dispose();
      release = [];
      for (const [id, entry] of catalog.entries) {
        for (const { target } of connectionRoutes(entry)) {
          if (target._tag !== "Goat2PenConnectionTarget") continue;
          release.push(subscribeNativeSecretChange(target.phoneKeyRef, () => invalidate(id)));
          release.push(
            subscribePenMachineRecords(secureStore, (nodeId, machine) => {
              if (target.nodeId !== nodeId) return;
              if (
                !machine ||
                machine.refusedAt !== undefined ||
                machine.environmentId !== id ||
                machine.phoneKeyRef !== target.phoneKeyRef ||
                machine.noisePub !== target.noisePub
              )
                invalidate(id);
            }),
          );
        }
      }
    },
    { immediate: true },
  );
  return () => {
    stop();
    for (const dispose of release) dispose();
  };
}

export function createMobileKeptSummaryPersistence() {
  const store = openStore();
  let accountLoad: Promise<string | null> | undefined;
  let accountWork = Promise.resolve();
  let failedAccount: { readonly id: string | null } | undefined;

  const readAccount = () =>
    (accountLoad ??= database((db) =>
      Effect.map(
        db.loadCache(botSummaryLocalId, cacheKind, botSummaryCloudAccountKey),
        Option.getOrNull,
      ),
    ).catch((error: unknown) => {
      accountLoad = undefined;
      throw error;
    }));
  const accountFingerprint = (id: string | null) => (id === null ? null : fingerprint(id));
  function observeAccount(id: string | null) {
    const update = async () => {
      const previous = await readAccount().catch(async (error: unknown) => {
        if (id === null) await store.purgeAll();
        throw error;
      });
      const next = await accountFingerprint(id);
      if (next === previous) return;
      if (previous !== null) await store.purgeAll();
      await database((db) =>
        next === null
          ? db.removeCache(botSummaryLocalId, cacheKind, botSummaryCloudAccountKey)
          : db.saveCache(botSummaryLocalId, cacheKind, botSummaryCloudAccountKey, 1, next),
      );
      accountLoad = Promise.resolve(next);
    };
    failedAccount = undefined;
    const work = accountWork.then(update, update);
    accountWork = work;
    void work.catch(() => {
      if (accountWork === work) failedAccount = { id };
    });
    return work;
  }

  return {
    store,
    accountAtom,
    pairingAtom,
    preparationAtom: environmentSession.preparedConnectionValueAtom,
    followPairings,
    observeAccount,
    startMaintenance(onChange: () => void, onFailure: () => void) {
      const maintain = async () => {
        await store.maintain(Date.now());
        if (failedAccount !== undefined) {
          await observeAccount(failedAccount.id);
          onChange();
        }
      };
      void maintain().catch(onFailure);
      attachForegroundResumeAppState(AppState, Platform.OS);
      return foregroundResumeCoordinator.subscribeResume("deferred", () => {
        void maintain().catch(onFailure);
      });
    },
    // A draft can finish proving the original Pen route after it detaches.
    // This proof is never used to read a profile, display cache, or grant.
    async initialDraftIdentity(registry: AtomRegistry.AtomRegistry, id: EnvironmentId) {
      const prepared = Option.getOrNull(registry.get(environmentSession.preparedConnectionValueAtom(id)));
      const target = prepared?.target;
      const entry = registry.get(environmentCatalog.catalogValueAtom).entries.get(id);
      if (!entry?.enabled || !target) return null;
      const account = registry.get(accountAtom);
      const observed = accountWork;
      let scope: string | null;
      if (target._tag === "Goat2PenConnectionTarget") {
        const matches = connectionRoutes(entry).some(({ target: peer }) =>
          peer._tag === "Goat2PenConnectionTarget" && penRoute(peer) === penRoute(target),
        );
        if (target.environmentId !== id || !matches) return null;
        [scope] = await Promise.all([penScope(target), observed]);
        if ((await readAccount()) !== (await accountFingerprint(account))) return null;
      } else {
        // Non-Pen transports require the same live prepared connection throughout.
        const scopes = await this.scopes(registry, id, true);
        scope = scopes.length === 1 ? scopes[0] ?? null : null;
      }
      if (!scope) return null;
      const identity = await fingerprint(JSON.stringify([account, scope]));
      if (
        accountWork !== observed ||
        registry.get(accountAtom) !== account ||
        registry.get(environmentCatalog.catalogValueAtom).entries.get(id) !== entry
      ) return null;
      return identity;
    },
    async scopes(registry: AtomRegistry.AtomRegistry, id: EnvironmentId, live: boolean) {
      const prepared = live
        ? registry.get(environmentSession.preparedConnectionValueAtom(id))
        : null;
      const observed = accountWork;
      await observed;
      const account = registry.get(accountAtom);
      const [savedAccount, expectedAccount] = await Promise.all([
        readAccount(),
        accountFingerprint(account),
      ]);
      // An account active in the previous process must be observed before restoring its cache.
      if (savedAccount !== expectedAccount) return [];
      const result = await resolveScopes.run(registry, { id, live });
      if (accountWork !== observed || registry.get(accountAtom) !== account) return [];
      if (live && registry.get(environmentSession.preparedConnectionValueAtom(id)) !== prepared)
        return [];
      if (result._tag === "Success") return result.value;
      throw new Error("Could not read the local pairing for the bot summary.");
    },
  };
}

export const mobileKeptSummaryPersistence = createMobileKeptSummaryPersistence();

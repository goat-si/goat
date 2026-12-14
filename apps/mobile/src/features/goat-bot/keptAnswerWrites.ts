import { deadlineStore } from "@goat2/client/clock";
import { connectionRoutes, type ConnectionCatalogEntry } from "@goat2/client-runtime/connection";
import * as Equal from "effect/Equal";
import {
  ChannelListBotsResult,
  ChannelListOpenAsksResult,
  type EnvironmentId,
} from "@goat2/contracts";
import type { Atom, AtomRegistry } from "effect/reactivity";
import * as Schema from "effect/Schema";

import { environmentCatalog } from "../../connection/catalog";
import { KEPT_SUMMARY_TTL, type createKeptSummaryStore, type KeptKind } from "./keptSummaryStore";

// A learned Pen address, relay list or display label does not replace either peer.
// Other route changes must pass a new secure-storage check before painting.
export function samePairings(before?: ConnectionCatalogEntry, after?: ConnectionCatalogEntry) {
  if (before === after) return true;
  if (!before?.enabled || !after?.enabled) return false;
  const routes = connectionRoutes(after);
  const previous = connectionRoutes(before);
  return (
    previous.length === routes.length &&
    previous.every(({ target, profile }, index) => {
      const next = routes[index];
      if (!next || !Equal.equals(profile, next.profile)) return false;
      const peer = next.target;
      if (target === peer) return true;
      if (target?._tag !== "Goat2PenConnectionTarget" || peer?._tag !== target._tag)
        return Equal.equals(target, peer);
      return (
        target.environmentId === peer.environmentId &&
        target.nodeId === peer.nodeId &&
        target.noisePub === peer.noisePub &&
        target.phoneKeyRef === peer.phoneKeyRef
      );
    })
  );
}

type Registry = AtomRegistry.AtomRegistry;
type Answer = { readonly timestamp: number; readonly value: unknown };
const isBots = Schema.is(ChannelListBotsResult);
const isAsks = Schema.is(ChannelListOpenAsksResult);

export interface AnswerPersistence {
  readonly store: ReturnType<typeof createKeptSummaryStore>;
  readonly scopes: (
    registry: Registry,
    id: EnvironmentId,
    live: boolean,
  ) => Promise<ReadonlyArray<string>>;
  readonly accountAtom: Atom.Atom<string | null>;
  readonly preparationAtom?: (id: EnvironmentId) => Atom.Atom<unknown>;
  readonly pairingAtom?: (id: EnvironmentId) => Atom.Atom<string | null>;
}

// A listing may beat both Clerk activation and route preparation. Keep at most one
// unresolved write per read, independent of mounted screens. Never rebind a known
// credential to a different one, even if the lookups complete in reverse order.
export function createAnswerWrites(
  registry: Registry,
  persistence: AnswerPersistence,
  changed: () => void,
  failed: () => void,
) {
  const pending = new Map<string, { stop: () => void; retry: () => void }>();
  const seen = new WeakSet<Answer>();
  const key = (id: EnvironmentId, kind: KeptKind) => kind + ":" + id;
  const cancel = (id: EnvironmentId, kind: KeptKind) => pending.get(key(id, kind))?.stop();
  const stop = () => {
    for (const write of pending.values()) write.stop();
  };
  const retry = () => {
    for (const write of pending.values()) write.retry();
  };
  function remember(id: EnvironmentId, kind: KeptKind, answer: Answer) {
    if (seen.has(answer)) return;
    seen.add(answer);
    cancel(id, kind);
    const { store, accountAtom } = persistence;
    const deadline = deadlineStore(answer.timestamp + KEPT_SUMMARY_TTL);
    if (deadline.getSnapshot()) return;
    const lease = store.lease(id);
    const pairing = persistence.pairingAtom?.(id);
    const route = () => (pairing ? registry.get(pairing) : null);
    let original = route();
    let account = registry.get(accountAtom);
    let entry = registry.get(environmentCatalog.catalogValueAtom).entries.get(id);
    // With more than one possible origin we need another live read after
    // preparation. A scope for the newly preferred route proves nothing about this answer.
    if (pairing && original === null && entry?.alternateRoutes?.length) return;
    let attempt = 0;
    const disposers: Array<() => void> = [];
    function finish() {
      ++attempt;
      pending.delete(key(id, kind));
      for (const dispose of disposers) dispose();
    }
    async function save() {
      const current = ++attempt;
      const next = route();
      const owner = registry.get(accountAtom);
      if (
        !store.isCurrent(lease) ||
        !entry?.enabled ||
        (original !== null && next !== null && original !== next) ||
        (account !== null && owner !== null && account !== owner)
      )
        return finish();
      original ??= next;
      account ??= owner;
      if ((pairing && !next) || (account !== null && owner === null)) return;
      const [scope] = await persistence.scopes(registry, id, true);
      if (attempt !== current || scope === undefined) return;
      if (
        !store.isCurrent(lease) ||
        route() !== next ||
        registry.get(accountAtom) !== owner ||
        (next !== null && scope.split(".", 1)[0] !== next)
      )
        return finish();
      if (kind === "bots" && isBots(answer.value))
        await store.keep(lease, "bots", scope, answer.timestamp, answer.value);
      else if (kind === "asks" && isAsks(answer.value))
        await store.keep(lease, "asks", scope, answer.timestamp, answer.value);
      if (attempt !== current) return;
      finish();
      if (store.isCurrent(lease)) changed();
    }
    const run = () => {
      void save().catch(failed);
    };
    pending.set(key(id, kind), { stop: finish, retry: run });
    disposers.push(deadline.subscribe(finish));
    // The native session can replace a prepared object without changing its
    // fingerprint. scopes() correctly rejects the overlapping lookup in that case.
    const preparation = persistence.preparationAtom?.(id) ?? pairing;
    if (preparation) disposers.push(registry.subscribe(preparation, run));
    disposers.push(
      registry.subscribe(environmentCatalog.catalogValueAtom, (catalog) => {
        const next = catalog.entries.get(id);
        if (entry === next) return;
        if (!samePairings(entry, next)) return finish();
        entry = next;
        run();
      }),
    );
    run();
  }
  return { remember, cancel, stop, retry };
}

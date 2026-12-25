// What a person typed or sent in a desktop window, while the window changes clients.
//
// A host restart gives the window a new endpoint, and the account has to be confirmed there again. Until then the last
// owner's queue stays in this window's memory, for as long as the window lives: no answer (Pen still starting, a
// timeout, the next restart) ends nothing. The same owner's next client takes it over, each message with its own
// clientRequestId and in order. Another account, a sign-out or a refusal (each gives another owner scope, or none) ends
// it, neither shown nor sent. It is never on disk in between: the stored queue is sealed under the old host's credential.
//
// What is typed while nobody is confirmed belongs to the window's own unverified client. It goes to the confirmed
// account when that is the one this window had before, or on a cold start when the answer is the first thing this
// window hears about the account. After a sign-in, a sign-out or another account it may be someone else's: it is dropped.
//
// Someone who uses the app without signing in is an owner like any other (hostIdentity.ts localUseScope). What was typed
// in this window while nobody was signed in is theirs, also when they choose local use only after the host answered.
import type { StoragePort } from "@goat2/client";
import type { HostClient } from "./client.ts";
import { hostAccountAnswered, hostOwnerScopes, localUseScope } from "./hostIdentity.ts";
import type { OutboxEntry } from "./outbox.ts";
import { ownerStores, priorOwnerStores } from "./secureSnapshot.ts";

/** Settles what a store holds for a client that goes, and returns how to hand it to the window's next one. */
export type TypedCarrier = (from: HostClient) => (to: HostClient) => void;
const carriers = new Set<TypedCarrier>();

/** The stores of typed text and files name themselves here, so this module (in the entry chunk) loads none of them. */
export function registerTypedCarrier(carrier: TypedCarrier): void {
  carriers.add(carrier);
}

/**
 * For a store that keeps typed text in memory per host client (a dialog, a form) and has no owner scope of its own.
 *
 * `presentOwner(client)` names the account a client's host confirmed: an opaque id, the same after a host restart and
 * another one after a sign-out. Use without an account has an id of its own, always the same. Null while nobody is
 * confirmed, for a ?host= page and in the hosted browser.
 *
 * `onSameOwner(listener)` calls `listener(from, to)` when `to` is this window's new client and what the person typed
 * under `from` is theirs there too: `from` had the same confirmed owner before a host restart, or nobody was confirmed
 * under `from` and the rules above give its text to `to`. Move the text from `from` to `to` then. After a wait for the
 * account both calls come, the earlier owner's client first, so joinTyped(there, moved) keeps the order. For another
 * account, a sign-out or a refusal nothing is called: never show `from`'s text again. While `to` has no confirmed owner,
 * the last owner's text waits, unseen, under its own client. It runs before React shows `to`. Returns an unsubscribe.
 */
export function presentOwner(client: HostClient): string | null {
  return hostOwnerScopes.get(client) ?? null;
}
const sameOwner = new Set<(from: HostClient, to: HostClient) => void>();
export function onSameOwner(listener: (from: HostClient, to: HostClient) => void): () => void {
  sameOwner.add(listener);
  return () => { sameOwner.delete(listener); };
}

/** Two texts for one place: neither is lost, the earlier one comes first. */
export function joinTyped(earlier: string, typed: string): string {
  if (typed.trim() === "" || typed === earlier) return earlier;
  return earlier.trim() === "" ? typed : earlier + "\n\n" + typed;
}

interface Kept {
  readonly client: HostClient;
  readonly owner: string;
  readonly entries: readonly OutboxEntry[];
  readonly storageScope: string;
  readonly store: StoragePort;
}

export function createOwnerHandover(outboxKey: (storageScope: string) => string) {
  let kept: Kept | null = null;
  let typed: ReadonlyArray<(to: HostClient) => void> = [];
  return {
    /** The last owner's messages wait for an answer about the account. */
    waiting: () => kept !== null,
    /** Before `client` retires. `restarted`: its endpoint is gone and nobody has said anything about the account. */
    leave(client: HostClient, restarted: boolean) {
      const carried = [...carriers].map((carrier) => carrier(client));
      const entries = client.outbox.list();
      const owner = hostOwnerScopes.get(client);
      const store = ownerStores.get(client);
      typed = owner ? [] : [...carried, (to) => { to.adoptOutboxEntries(entries); }, (to) => { for (const moved of sameOwner) moved(client, to); }];
      if (restarted && owner && store && client.storageScope) kept = { client, owner, entries, storageScope: client.storageScope, store };
    },
    /** `next` took over. */
    settle(next: HostClient, restarted: boolean) {
      const owner = hostOwnerScopes.get(next);
      const unanswered = !owner && restarted;
      const prior = kept;
      if (!unanswered) kept = null;
      const same = prior ? unanswered || prior.owner === owner : owner === localUseScope() || (!hostAccountAnswered() && (owner !== undefined || unanswered));
      if (same && prior && owner) {
        priorOwnerStores.set(next, prior);
        next.adoptOutboxEntries(prior.entries);
        for (const moved of sameOwner) moved(prior.client, next);
        try {
          if (next.storageScope !== prior.storageScope) prior.store.removeItem(outboxKey(prior.storageScope));
        } catch {
          // Storage refused: the old list stays behind, sealed under a credential no host has any more.
        }
      }
      if (same) for (const deliver of typed) deliver(next);
      typed = [];
    },
  };
}

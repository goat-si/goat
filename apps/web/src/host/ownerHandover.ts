// A desktop host restart gives this window a new endpoint, and a new client once the account is confirmed there. What
// the person still had to send stays in this window's memory in between, for as long as the window lives or until an
// answer about the account: the same owner's next client takes it over, with each message's own clientRequestId and in
// order. Another account, a sign-out or a refusal (each gives another owner scope, or none) ends it, neither shown nor
// sent. No answer (Pen still starting, a timeout, the next restart) ends nothing. Never on disk: the queue is stored
// sealed under the credential, which is gone with the old host.
import type { StoragePort } from "@goat2/client";
import type { HostClient } from "./client.ts";
import { hostOwnerScopes } from "./hostIdentity.ts";
import type { OutboxEntry } from "./outbox.ts";
import { ownerStores, priorOwnerStores } from "./secureSnapshot.ts";

interface Kept {
  readonly owner: string;
  readonly entries: readonly OutboxEntry[];
  readonly storageScope: string;
  readonly store: StoragePort;
}

export function createOwnerHandover(outboxKey: (storageScope: string) => string) {
  let kept: Kept | null = null;
  return {
    /** An owner's text and messages wait for an answer about the account. */
    waiting: () => kept !== null,
    /** The endpoint of this retired client is gone. A client nobody was confirmed for changes nothing. */
    keep(retired: HostClient) {
      const owner = hostOwnerScopes.get(retired);
      const store = ownerStores.get(retired);
      if (owner && store && retired.storageScope) kept = { owner, entries: retired.outbox.list(), storageScope: retired.storageScope, store };
    },
    /** `next` took over. Without a confirmed owner it only ends the wait when the account did answer. */
    settle(next: HostClient, unanswered: boolean) {
      const owner = hostOwnerScopes.get(next);
      if (!owner && unanswered) return;
      const prior = kept;
      kept = null;
      if (!prior || prior.owner !== owner) return;
      priorOwnerStores.set(next, prior);
      next.adoptOutboxEntries(prior.entries);
      if (next.storageScope !== prior.storageScope) prior.store.removeItem(outboxKey(prior.storageScope));
    },
  };
}

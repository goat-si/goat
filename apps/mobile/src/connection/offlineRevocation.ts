/**
 * Connects the Pen refusal answers to the offline approval data (Part 9 P9-2).
 *
 * Only the machine's definite "no longer listed" answer counts as a revocation: a plain 4401 also comes
 * while GOAT on that machine restarts, updates or runs another channel (`penPairing.ts`), so it never
 * wipes anything. A refusal fails the machine's offline data closed (an active tombstone; the sealed
 * outbox and its data key deleted). The machine naming this phone again (its phone_hello after a new
 * pairing) lifts the refusal and keeps the tombstone's floor, so approvals decided before it stay refused.
 *
 * Every answer names the phone key it was about. Once a machine named this phone under a key, a refusal for any
 * other key is stale (a socket dialled with the key a re-pairing replaced) and changes nothing.
 */

export interface OfflineRevocationDeps {
  readonly wipeRevoked: (environmentId: string) => Promise<unknown>;
  readonly reinstate: (environmentId: string) => Promise<void>;
  readonly onError?: (operation: "wipe" | "reinstate", error: unknown) => void;
}

export interface OfflineRevocation {
  /** The machine answered that it no longer lists this phone. */
  readonly refused: (environmentId: string | undefined, phoneKeyRef: string) => Promise<void>;
  /** The machine named this phone again (phone_hello). */
  readonly admitted: (environmentId: string | undefined, phoneKeyRef: string) => Promise<void>;
}

export function createOfflineRevocation(deps: OfflineRevocationDeps): OfflineRevocation {
  // One call at a time per machine, in the order they came, so a refusal and the admission after it
  // never swap; the last applied answer per machine skips the wipe every redial would repeat.
  const chains = new Map<string, Promise<void>>();
  const applied = new Map<string, { readonly answer: "refused" | "admitted"; readonly phoneKeyRef: string }>();
  /** The key each machine last named this phone under. */
  const admittedKeys = new Map<string, string>();
  const run = (
    environmentId: string,
    answer: "refused" | "admitted",
    phoneKeyRef: string,
    call: () => Promise<unknown>,
  ): Promise<void> => {
    const next = (chains.get(environmentId) ?? Promise.resolve()).then(async () => {
      if (answer === "refused") {
        const admittedKey = admittedKeys.get(environmentId);
        if (admittedKey !== undefined && admittedKey !== phoneKeyRef) return;
        const last = applied.get(environmentId);
        if (last?.answer === "refused" && last.phoneKeyRef === phoneKeyRef) return;
      } else {
        admittedKeys.set(environmentId, phoneKeyRef);
      }
      try {
        await call();
        applied.set(environmentId, { answer, phoneKeyRef });
      } catch (error) {
        applied.delete(environmentId);
        deps.onError?.(answer === "refused" ? "wipe" : "reinstate", error);
      }
    });
    chains.set(environmentId, next);
    void next.then(() => {
      if (chains.get(environmentId) === next) chains.delete(environmentId);
    });
    return next;
  };
  return {
    refused: async (environmentId, phoneKeyRef) => {
      if (!environmentId) return;
      await run(environmentId, "refused", phoneKeyRef, () => deps.wipeRevoked(environmentId));
    },
    admitted: async (environmentId, phoneKeyRef) => {
      if (!environmentId) return;
      await run(environmentId, "admitted", phoneKeyRef, () => deps.reinstate(environmentId));
    },
  };
}

/** The app's instance: the store and the wipe load on first use, never at startup. */
export const offlineRevocation: OfflineRevocation = createOfflineRevocation({
  wipeRevoked: async (environmentId) =>
    (await import("./revocation-wipe")).wipeRevokedEnvironment(environmentId, "ws-4401"),
  reinstate: async (environmentId) =>
    (await import("../persistence/encrypted-offline-store")).encryptedOfflineStore.reinstate(
      environmentId,
    ),
  onError: (operation, error) => {
    console.warn(`Could not ${operation} this machine's offline approvals`, error);
  },
});

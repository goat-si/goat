// The one in-memory draft store for secret request cards. The composer writes a pasted key into it when the
// person chooses to fill an open card, and the card reads it. Nothing here is saved or synced.
import { useSyncExternalStore } from "react";
import {
  createSecretRequestDraftStore,
  type SecretRequestDraft,
} from "@goat2/client-runtime/secret-request-drafts";

export const secretRequestDrafts = createSecretRequestDraftStore();

export function secretRequestDraftKey(threadId: string, requestId: string): string {
  return threadId + "\u0000" + requestId;
}

export function useSecretRequestDraft(requestKey: string): SecretRequestDraft {
  return useSyncExternalStore(
    secretRequestDrafts.subscribe,
    () => secretRequestDrafts.read(requestKey),
    () => secretRequestDrafts.read(requestKey),
  );
}

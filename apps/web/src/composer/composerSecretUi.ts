// Small in-memory state for the composer's secret surfaces: which draft has the Add secret dialog open, and which draft
// just sent a message that contained a key. It holds names of providers only, never a value.
import { useSyncExternalStore } from "react";
import { moveNewThreadSecrets, secretScopeForRawDraftKey } from "./composerSecretStore.ts";

export interface SentSecretNotice {
  readonly providers: ReadonlyArray<string>;
}

let dialogScope: string | null = null;
const notices = new Map<string, SentSecretNotice>();
const listeners = new Set<() => void>();

function emit(): void {
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function openAddSecretDialog(scopeKey: string): void {
  dialogScope = scopeKey;
  emit();
}

export function closeAddSecretDialog(): void {
  dialogScope = null;
  emit();
}

export function useAddSecretDialogOpen(scopeKey: string): boolean {
  return useSyncExternalStore(subscribe, () => dialogScope === scopeKey, () => false);
}

export function useSentSecretNotice(scopeKey: string): SentSecretNotice | null {
  return useSyncExternalStore(subscribe, () => notices.get(scopeKey) ?? null, () => null);
}

export function dismissSentSecretNotice(scopeKey: string): void {
  if (notices.delete(scopeKey)) emit();
}

/** The new thread's keys and warning follow it to the thread its first message created. */
export function moveNewThreadSecretState(threadKey: string): void {
  moveNewThreadSecrets(threadKey);
  const from = secretScopeForRawDraftKey(null);
  const notice = notices.get(from);
  if (!notice) return;
  notices.delete(from);
  notices.set(secretScopeForRawDraftKey(threadKey), notice);
  emit();
}

const PROVIDER_LABELS: Readonly<Record<string, string>> = {
  anthropic: "Anthropic",
  openrouter: "OpenRouter",
  openai: "OpenAI",
  github: "GitHub",
  google: "Google",
  slack: "Slack",
  stripe: "Stripe",
  aws: "AWS",
  groq: "Groq",
  xai: "xAI",
  npm: "npm",
  huggingface: "Hugging Face",
  sendgrid: "SendGrid",
  linear: "Linear",
};

/** Call with every sent message. The scan runs in its own chunk and only when the text could hold a key. */
export async function noteSentSecrets(rawDraftKey: string | null | undefined, sentText: string): Promise<void> {
  const { mayContainPastedSecret, detectPastedSecrets } = await import("@goat2/client-runtime/secret-paste");
  if (!mayContainPastedSecret(sentText)) return;
  const found = detectPastedSecrets(sentText);
  if (found.length === 0) return;
  const providers = [...new Set(found.flatMap((span) => PROVIDER_LABELS[span.kind] ?? []))];
  notices.set(secretScopeForRawDraftKey(rawDraftKey), { providers });
  emit();
}

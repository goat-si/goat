// Small in-memory state for the composer's secret surfaces: which draft has the Add secret dialog open, and which draft
// just sent a message that contained a key. It holds names of providers only, never a value.
import { useSyncExternalStore } from "react";
import { secretScopeForRawDraftKey } from "./composerSecretStore.ts";

export interface SentSecretNotice {
  readonly providers: ReadonlyArray<string>;
}

let dialogScope: string | null = null;
let returnFocus: (() => void) | null = null;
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

/** `onClosed` gives focus back to where the person was. */
export function openAddSecretDialog(scopeKey: string, onClosed: (() => void) | null = null): void {
  dialogScope = scopeKey;
  returnFocus = onClosed;
  emit();
}

export function closeAddSecretDialog(): void {
  dialogScope = null;
  const focusBack = returnFocus;
  returnFocus = null;
  emit();
  focusBack?.();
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
  "gitlab-token": "GitLab",
};

/**
 * Call with every message that was sent, with the thread that received it. It uses the same detection as a paste, which
 * loads in its own chunk.
 */
export async function noteSentSecrets(rawDraftKey: string | null | undefined, sentText: string): Promise<void> {
  const [{ extractIsolatedSecrets }, { detectPastedSecrets }] = await Promise.all([
    import("./composerSecretIsolation.ts"),
    import("@goat2/client/secret-paste"),
  ]);
  const { extracted } = extractIsolatedSecrets({ text: sentText });
  if (extracted.length === 0) return;
  const kinds = [...detectPastedSecrets(sentText).map((span) => span.kind), ...extracted.map((item) => item.ruleId)];
  const providers = [...new Set(kinds.flatMap((kind) => PROVIDER_LABELS[kind] ?? []))];
  notices.set(secretScopeForRawDraftKey(rawDraftKey), { providers });
  emit();
}

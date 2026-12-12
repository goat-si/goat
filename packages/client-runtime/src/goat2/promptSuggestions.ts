import type { PromptSuggestion } from "@goat2/contracts-rs";

// The host's next-prompt suggestion per thread (`prompt_suggestion` frames, live only, never stored), as the thread
// subscription last heard it. A composer reads it through `getGoat2PromptSuggestion` and `subscribeGoat2PromptSuggestions`
// (a useSyncExternalStore pair); a thread reset or a null frame clears it.

const suggestions = new Map<string, PromptSuggestion>();
const listeners = new Set<() => void>();

const keyOf = (environmentId: string, threadId: string) => `${environmentId}\u0000${threadId}`;

export function setGoat2PromptSuggestion(
  environmentId: string,
  threadId: string,
  suggestion: PromptSuggestion | null,
): void {
  const key = keyOf(environmentId, threadId);
  const previous = suggestions.get(key) ?? null;
  if (previous === suggestion) return;
  if (suggestion === null) suggestions.delete(key);
  else suggestions.set(key, suggestion);
  for (const listener of listeners) listener();
}

export function getGoat2PromptSuggestion(environmentId: string, threadId: string): PromptSuggestion | null {
  return suggestions.get(keyOf(environmentId, threadId)) ?? null;
}

export function subscribeGoat2PromptSuggestions(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function clearGoat2PromptSuggestionsForTests(): void {
  suggestions.clear();
  for (const listener of listeners) listener();
}

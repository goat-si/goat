import type { PromptSuggestion } from "@goat2/contracts-rs";

// The host's next-prompt suggestion per thread (`prompt_suggestion` frames, live only, never stored), as the thread
// subscription last heard it. A composer reads it through `getGoat2PromptSuggestion` and `subscribeGoat2PromptSuggestions`
// (a useSyncExternalStore pair); a thread reset or a null frame clears it. Dismissing hides the suggestion for the run it
// follows, so a resubscribe that replays it does not bring it back; the next run's suggestion shows again.

const suggestions = new Map<string, PromptSuggestion>();
const dismissedRunIds = new Map<string, string>();
const listeners = new Set<() => void>();

const keyOf = (environmentId: string, threadId: string) => `${environmentId}\u0000${threadId}`;

const notify = () => {
  for (const listener of listeners) listener();
};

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
  notify();
}

/** The thread's suggestion, or null when there is none or the person dismissed the one for this run. */
export function getGoat2PromptSuggestion(environmentId: string, threadId: string): PromptSuggestion | null {
  const key = keyOf(environmentId, threadId);
  const suggestion = suggestions.get(key) ?? null;
  if (suggestion === null || dismissedRunIds.get(key) === suggestion.sourceRunId) return null;
  return suggestion;
}

/** Hides the thread's current suggestion for the run it follows (x, typing, or taking it into the composer). */
export function dismissGoat2PromptSuggestion(environmentId: string, threadId: string): void {
  const key = keyOf(environmentId, threadId);
  const suggestion = suggestions.get(key);
  if (suggestion === undefined || dismissedRunIds.get(key) === suggestion.sourceRunId) return;
  dismissedRunIds.set(key, suggestion.sourceRunId);
  notify();
}

export function subscribeGoat2PromptSuggestions(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function clearGoat2PromptSuggestionsForTests(): void {
  suggestions.clear();
  dismissedRunIds.clear();
  notify();
}

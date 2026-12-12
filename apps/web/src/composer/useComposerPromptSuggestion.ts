import type { PromptSuggestion } from "@goat2/contracts-rs";
import { useState } from "react";

import type { ComposerSuggestion } from "./ComposerSuggestionGhost.tsx";

/** What decides whether the empty composer may offer the host's next-prompt suggestion. */
export interface PromptSuggestionGate {
  readonly suggestion: PromptSuggestion | null | undefined;
  /** No run is going and the composer is the thread's own (no queued edit, question dock or disabled input). */
  readonly idle: boolean;
  /** Something waits for the person (an approval or a question). */
  readonly needsYou: boolean;
  readonly planMode: boolean;
}

/** The suggestion to show, or null: only for a finished turn nobody is waiting on, outside plan mode, not dismissed. */
export function shownPromptSuggestion(
  gate: PromptSuggestionGate,
  dismissedRunId: string | null,
): PromptSuggestion | null {
  const suggestion = gate.suggestion ?? null;
  if (suggestion === null || !gate.idle || gate.needsYou || gate.planMode) return null;
  return suggestion.sourceRunId === dismissedRunId ? null : suggestion;
}

/**
 * The thread composer's suggestion with its dismissal: Esc, typing or taking it in hides it for the run it follows; the
 * next run's suggestion shows again.
 */
export function useComposerPromptSuggestion(gate: PromptSuggestionGate): ComposerSuggestion | null {
  const [dismissedRunId, setDismissedRunId] = useState<string | null>(null);
  const shown = shownPromptSuggestion(gate, dismissedRunId);
  if (shown === null) return null;
  return { text: shown.text, onDismiss: () => setDismissedRunId(shown.sourceRunId) };
}

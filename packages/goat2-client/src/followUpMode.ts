// Parity-Pair: crates/goat2-client-core/src/thread_control/turn_state.rs
// The input mode a composer sends a message with, shared by Web and Mobile:
// - A thread with card.followUpMode === "collect" always preserves "collect" (the host's InputMode::Collect).
// - While a turn is running, respects the user's client setting followUpBehavior ("queue" -> "followup", "steer" -> "steer")
//   and flips it for one message when alternateModifier is held (Mod+Enter / Mod+Shift+Enter / Mod+Click; adapted from GOAT v1
//   packages/client-runtime/src/state/composerDispatch.ts @916b5ccc1b2).
// - When idle or called without runtime options, falls back to the thread's own follow-up rule.
import type { InputModeKnown, ThreadCard } from "@goat2/contracts-rs";

export type FollowUpBehaviorSetting = "queue" | "steer";

export interface ResolveFollowUpModeOptions {
  /** User's client setting (`ClientSettings["followUpBehavior"]`). */
  readonly followUpBehavior?: FollowUpBehaviorSetting | undefined;
  /** True when the target thread currently has an active turn running. */
  readonly running?: boolean | undefined;
  /** True when the user triggered the one-shot opposite-action modifier (Mod+Enter / Mod+Shift+Enter / Mod+Click). */
  readonly alternateModifier?: boolean | undefined;
}

export function followUpModeOf(
  card: Pick<ThreadCard, "followUpMode"> | null | undefined,
  options?: ResolveFollowUpModeOptions,
): InputModeKnown {
  const mode = card?.followUpMode;
  if (mode === "collect") return "collect";

  if (options?.running) {
    const baseAction: FollowUpBehaviorSetting =
      options.followUpBehavior ?? (mode === "steer" ? "steer" : "queue");
    const effectiveAction: FollowUpBehaviorSetting = options.alternateModifier
      ? baseAction === "queue"
        ? "steer"
        : "queue"
      : baseAction;
    return effectiveAction === "steer" ? "steer" : "followup";
  }

  return mode === "steer" ? "steer" : "followup";
}

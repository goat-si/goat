// Web shim over @goat2/client followUpMode (the send-mode rule lives there); Web adds the composer send button labels.
import type { FollowUpBehaviorSetting } from "@goat2/client";
import type { ThreadCard } from "./wire.ts";

export { followUpModeOf, type FollowUpBehaviorSetting, type ResolveFollowUpModeOptions } from "@goat2/client";

export function followUpSendButtonLabels(input: {
  readonly editing: boolean;
  readonly running: boolean;
  readonly card: Pick<ThreadCard, "followUpMode"> | null | undefined;
  readonly followUpBehavior: FollowUpBehaviorSetting;
  readonly macPlatform: boolean;
}): { readonly ariaLabel: string; readonly title?: string } {
  if (input.editing) return { ariaLabel: "Save queued message" };
  if (!input.running) return { ariaLabel: "Send" };
  if (input.card?.followUpMode === "collect") return { ariaLabel: "Send" };
  const modLabel = input.macPlatform ? "⌘" : "Ctrl";
  const alternate: FollowUpBehaviorSetting = input.followUpBehavior === "queue" ? "steer" : "queue";
  return {
    ariaLabel:
      input.followUpBehavior === "steer"
        ? "Send (steers the running turn)"
        : "Send (queues behind the running turn)",
    title: `Click to ${input.followUpBehavior}, ${modLabel}-click to ${alternate}`,
  };
}

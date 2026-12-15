import { isUsageLimitsCommand } from "@goat2/shared/usageLimits";

/** A typed GOAT command that send runs locally instead of sending to the provider. */
export function resolveComposerSendIntercept(input: {
  readonly text: string;
  readonly attachmentCount: number;
  readonly usageLimitsOffered: boolean;
  /** The composer belongs to an existing thread, where /fork and /clear are always GOAT's. */
  readonly inThread: boolean;
  /** The thread's Board is available, so /board opens it instead of reaching the provider. */
  readonly boardOffered?: boolean;
}): "usage-limits" | "fork" | "clear" | "status" | "board" | null {
  const trimmedLower = input.text.trim().toLowerCase();
  if (trimmedLower === "/status") return "status";
  if (input.boardOffered && trimmedLower === "/board" && input.attachmentCount === 0) return "board";
  if (input.usageLimitsOffered && isUsageLimitsCommand(input.text) && input.attachmentCount === 0) {
    return "usage-limits";
  }
  // Attachments stay in the draft for the next message.
  if (input.inThread && trimmedLower === "/fork") return "fork";
  if (input.inThread && trimmedLower === "/clear" && input.attachmentCount === 0) return "clear";
  return null;
}

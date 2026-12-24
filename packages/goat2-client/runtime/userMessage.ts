// Parity-Pair: crates/goat2-client-core/src/internal_delivery/wakes.rs
// Parity-Pair: crates/goat2-client-core/src/internal_delivery.rs
import {
  type GuestMessageAttribution,
  type OrchestrationV2Actor,
  type OrchestrationV2CreationSource,
  type OrchestrationV2IdleCompaction,
  ScheduledTaskId,
} from "@goat2/contracts";
import {
  splitStandingInstructions,
  type StandingInstructionsBlock,
} from "@goat2/client/standing-instructions";
import { isAttachmentOnlyBootstrapPrompt } from "./shared/attachmentOnlyPrompt.ts";

/** The working row while GOAT's own compaction runs. */
export const IDLE_COMPACTING_LABELS = {
  beforeCacheExpires: "Compacting before the cache expires…",
  onReturn: "Compacting…",
} satisfies Record<OrchestrationV2IdleCompaction, string>;

/** Leads the finished compaction's token counts, in place of "Context compacted". */
export const IDLE_COMPACTION_TITLES = {
  beforeCacheExpires: "Context automatically compacted before cache expiry",
  onReturn: "Context compacted before sending",
} satisfies Record<OrchestrationV2IdleCompaction, string>;

const LEGACY_AUTOMATION_PREFIX = /^\[Triggered by schedule task: [^\r\n]+\]\r?\n\r?\n/;
const LEGACY_AUTOMATION_MESSAGE_ID = /^scheduled-task-message:(.+):\d+:(?:scheduled|manual)$/;

interface PresentedUserMessage {
  readonly id?: string;
  readonly role: string;
  readonly text: string;
  readonly createdBy?: OrchestrationV2Actor;
  readonly creationSource?: OrchestrationV2CreationSource;
  readonly scheduledTaskId?: ScheduledTaskId | undefined;
  readonly context?: { readonly guest?: GuestMessageAttribution | undefined } | undefined;
}

interface UserMessageSender {
  readonly text: string;
  readonly attribution: "automation" | "agent" | "goat2" | "guest" | null;
  readonly scheduledTaskId: ScheduledTaskId | undefined;
  /** Set when `attribution` is "guest". */
  readonly guestName?: string;
}

/**
 * Text and sender label for a user-role message. A thread an agent launched carries the standing
 * instructions GOAT put in front of its first message; they come back separately so clients can
 * show them collapsed.
 */
export function resolveUserMessagePresentation(
  message: PresentedUserMessage,
): UserMessageSender & { readonly standingInstructions: StandingInstructionsBlock | null } {
  const split =
    message.role === "user" && message.createdBy === "agent"
      ? splitStandingInstructions(message.text)
      : { block: null, text: message.text };
  return {
    ...resolveSender({ ...message, text: split.text }),
    standingInstructions: split.block,
  };
}

function resolveSender(message: PresentedUserMessage): UserMessageSender {
  if (message.role !== "user") {
    return { text: message.text, attribution: null, scheduledTaskId: undefined };
  }
  // The stored text names the guest for the agent; people see the guest's own words.
  const guest = message.context?.guest;
  if (guest !== undefined) {
    return {
      text: guest.text,
      attribution: "guest",
      scheduledTaskId: undefined,
      guestName: guest.name,
    };
  }
  if (message.scheduledTaskId !== undefined) {
    return {
      text: message.text,
      attribution: "automation",
      scheduledTaskId: message.scheduledTaskId,
    };
  }
  const legacyPrefix = LEGACY_AUTOMATION_PREFIX.exec(message.text);
  const legacyTaskId = legacyPrefix
    ? LEGACY_AUTOMATION_MESSAGE_ID.exec(message.id ?? "")?.[1]
    : undefined;
  if (legacyPrefix !== null && (legacyTaskId !== undefined || message.createdBy === "agent")) {
    return {
      text: message.text.slice(legacyPrefix[0].length),
      attribution: "automation",
      scheduledTaskId: legacyTaskId === undefined ? undefined : ScheduledTaskId.make(legacyTaskId),
    };
  }
  return {
    // The agent needs words to start a turn; people sent only the attachments.
    text: isAttachmentOnlyBootstrapPrompt(message.text) ? "" : message.text,
    attribution:
      message.createdBy !== "agent"
        ? null
        : message.creationSource === "server"
          ? "goat2"
          : "agent",
    scheduledTaskId: undefined,
  };
}

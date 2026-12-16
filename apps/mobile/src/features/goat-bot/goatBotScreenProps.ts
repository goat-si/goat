import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { BotProfile, ChannelTaskId, ScopedThreadRef } from "@goat2/contracts";
import type { ComponentType, ReactNode } from "react";
import type { MobileBotApprovalSlot } from "./MobileBotApprovals";
import type { MobileRestoreMember } from "./MobileDeletedBotBanner";
import type { GoatBotVisitSnapshot } from "./useGoatBotVisitSnapshot";

export type ThreadSelection = Pick<EnvironmentThreadShell, "environmentId" | "id">;

export interface GoatBotScreenProps {
  readonly visible: boolean;
  /**
   * The chat's route and the owner of the settings sheet straight above it (null when none): while
   * that sheet is the chat's own, the conversation stays drawn behind it. Everything that needs focus
   * still follows visible.
   */
  readonly ownSheet?: { readonly routeKey: string; readonly coveringOwner: string | null };
  /** False while the app is in the background, where GOAT Bot's steps are not read. */
  readonly foreground?: boolean;
  /** Focused and the app active: what the screen shows has been seen. */
  readonly seen?: boolean;
  readonly taskId?: ChannelTaskId;
  readonly attentionRequest?: string | undefined;
  /** The title the screen that opened this task carried, for a task the list no longer holds. */
  readonly taskTitle?: string | undefined;
  /** A member bot whose conversation this is; the main bot's when absent. */
  readonly member?: BotProfile | null;
  /** Where the person had read the main chat up to when this visit began. */
  readonly readSnapshot?: GoatBotVisitSnapshot | null;
  /** The main bot's profile, which names its chat; absent before the server keeps profiles. */
  readonly main?: BotProfile | null;
  /** Active/listed bots on this computer, used for top `@` bot tagging and `@` autocomplete. */
  readonly rosterBots?: ReadonlyArray<BotProfile> | undefined;
  readonly templateRetry?: ReactNode;
  /** Stops the bot's running turn, for Switch now on a provider switch that waits for it. */
  readonly onSendQueuedNow?: import("./GoatBotQueuedSendNow").SendQueuedBotMessage;
  readonly onStopBotTurn?: import("./GoatBotDeferredSwitch").StopBotTurn;
  /** Restores a deleted member, or why not now; absent when this person may not manage bots. */
  readonly onRestoreMember?: MobileRestoreMember | undefined;
  readonly onSelectThread?: (thread: ThreadSelection) => void;
  readonly questionCards?: ComponentType<ScopedThreadRef> | undefined;
  readonly approvalCards?: MobileBotApprovalSlot;
  /** Floating tabs cover the bottom of the screen; the composer rests above them. */
  readonly floatingTabs?: { readonly bottomSafeArea: number };
}

import type { MarkdownStyleSets } from "../threadMarkdownStyles";
import { useMarkdownImageSource } from "../../../native/useMarkdownImageSource";
import type { WorkflowOpening } from "@goat2/client-runtime/state/subagentRuntime";
import type { RunId } from "@goat2/contracts";
import { useMemo } from "react";
import type { ColorValue } from "react-native";
import type { ReviewCommentColors } from "../../review/ReviewCommentCard";
import { deriveThreadWorkLogSizing } from "../../../lib/layout";
import type { DisclosureLayout } from "./DisclosureRow";
import type { ThreadFeedProps } from "./types";

/**
 * The keys LegendList and IsolatedFeedEntry compare: one appearance object every row shares,
 * and the extra data that makes LegendList re-run renderItem for row-local changes.
 */
export function useThreadFeedListData(
  props: ThreadFeedProps,
  input: {
    readonly setupDetails: { readonly isOpen: boolean };
    readonly formatMessageTime: (input: string) => string;
    readonly disclosureLayout: DisclosureLayout | null;
    readonly duoColumns: boolean;
    readonly reduceMotion: boolean;
    readonly workRowSizing: ReturnType<typeof deriveThreadWorkLogSizing>;
    readonly iconSubtleColor: ColorValue;
    readonly markdownStyles: MarkdownStyleSets;
    readonly resolveImageSource: ReturnType<typeof useMarkdownImageSource>;
    readonly reviewCommentColors: ReviewCommentColors;
    readonly themeAppearance: "light" | "dark";
    readonly userBubbleColor: ColorValue;
    readonly viewportWidth: number;
    readonly contentWidth: number;
    readonly workflowOpening: WorkflowOpening | null;
    readonly unsettledTurnId: RunId | null;
    readonly copiedRowId: string | null;
    readonly expandedWorkRows: Record<string, boolean>;
  },
) {
  const {
    setupDetails,
    formatMessageTime,
    disclosureLayout,
    duoColumns,
    reduceMotion,
    workRowSizing,
    iconSubtleColor,
    markdownStyles,
    resolveImageSource,
    reviewCommentColors,
    themeAppearance,
    userBubbleColor,
    viewportWidth,
    contentWidth,
    workflowOpening,
    unsettledTurnId,
    copiedRowId,
    expandedWorkRows,
  } = input;
  const worktreeSetupSnapshot = props.worktreeSetup?.snapshot ?? null;
  const worktreeSetupTurnStarted = props.worktreeSetup?.turnStarted ?? false;
  const worktreeSetupDetailsSnapshot = props.worktreeSetupDetails?.snapshot ?? null;
  const detailEnvId = props.detailRef?.environmentId ?? null;
  const detailThreadId = props.detailRef?.threadId ?? null;
  const stableDetailRef = useMemo(
    () =>
      detailEnvId !== null && detailThreadId !== null
        ? { environmentId: detailEnvId, threadId: detailThreadId }
        : null,
    [detailEnvId, detailThreadId],
  );
  // Global appearance key shared by every IsolatedFeedEntry: excludes per-row flags
  // (`unsettledTurnId`, `copiedRowId`, `dispatchingMessageId`, `canEditPending`,
  // `expandedWorkRows`) so turn start/settle or row-local state never invalidates
  // every mounted historical row.
  const canEditPending = props.onEditPendingMessage !== null;
  const listAppearanceData = useMemo(
    () => ({
      setupDetailsOpen: setupDetails.isOpen,
      formatMessageTime,
      detailRef: stableDetailRef,
      environmentId: props.environmentId,
      threadId: props.threadId,
      workspaceRoot: props.workspaceRoot,
      threadTitle: props.threadTitle,
      duoColumns,
      onUseArtifactTemplate: props.onUseArtifactTemplate,
      // Handoff cards read it through renderItem; a visible card must follow a reconnect.
      offline: props.offline,
      reduceMotion,
      worktreeSetupSnapshot,
      worktreeSetupTurnStarted,
      worktreeSetupDetailsSnapshot,
      preparingWorktree: props.preparingWorktree,
      workRowSizing,
      iconSubtleColor,
      markdownStyles,
      resolveImageSource,
      reviewCommentColors,
      themeAppearance,
      userBubbleColor,
      viewportWidth,
      contentWidth,
      skills: props.skills,
      workflowOpening,
    }),
    [
      setupDetails.isOpen,
      formatMessageTime,
      stableDetailRef,
      props.environmentId,
      props.threadId,
      props.workspaceRoot,
      props.threadTitle,
      duoColumns,
      props.onUseArtifactTemplate,
      props.offline,
      reduceMotion,
      worktreeSetupSnapshot,
      worktreeSetupTurnStarted,
      worktreeSetupDetailsSnapshot,
      props.preparingWorktree,
      workRowSizing,
      iconSubtleColor,
      markdownStyles,
      resolveImageSource,
      reviewCommentColors,
      themeAppearance,
      userBubbleColor,
      viewportWidth,
      contentWidth,
      props.skills,
      workflowOpening,
    ],
  );
  // LegendList only re-runs renderItem for unchanged data rows when extraData changes;
  // include row-local triggers and outer DisclosureRow motion here while IsolatedFeedEntry
  // keeps a stable appearanceKey and bails out on unaffected rows.
  const listExtraData = useMemo(
    () => ({
      listAppearanceData,
      disclosureLayout,
      dispatchingMessageId: props.dispatchingMessageId,
      canEditPending,
      unsettledTurnId,
      copiedRowId,
      expandedWorkRows,
    }),
    [
      listAppearanceData,
      disclosureLayout,
      props.dispatchingMessageId,
      canEditPending,
      unsettledTurnId,
      copiedRowId,
      expandedWorkRows,
    ],
  );
  return { stableDetailRef, canEditPending, listAppearanceData, listExtraData };
}

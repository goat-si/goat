import type { ColorValue } from "react-native";
import { ThreadFeedMessageFrame } from "../ThreadFeedMessageFrame";
import { useSetupDetails } from "../use-setup-details";
import { FeedEntryShimmerContext } from "../work-shimmer-arbiter";
import {
  WorktreePreparingHeader,
  WorktreeSetupCard,
  WorktreeSetupDetailsLink,
} from "../worktree-setup-card";
import type { RunId } from "@goat2/contracts";
import { MessageImageGalleryScope } from "../MessageImageGalleryScope";
import { TurnThreadTargetsContext } from "../turnThreadCards.logic";
import { TurnArtifactsContext } from "../turnArtifactCards";
import type { ThreadFeedRow } from "../pending-thread-feed";
import { DisclosureRow, type DisclosureLayout } from "./DisclosureRow";
import { deriveIsolatedFeedRowProps, IsolatedFeedEntry } from "./IsolatedFeedEntry";
import { renderFeedEntry } from "./renderFeedEntry";
import { rowTracksWidgetSizeVisible, ThreadMediaVisibility } from "./ThreadMediaVisibility";
import type { deriveThreadFeedSetupRows } from "./threadFeedSetupRows";
import type { FeedEntryRenderProps, ThreadFeedProps } from "./types";
import type { useThreadFeedRowLookups } from "./useThreadFeedRowLookups";

type ThreadFeedRowContext = {
  readonly props: ThreadFeedProps;
  readonly failedRunIds: ReadonlySet<RunId>;
  readonly terminalAssistantMessageIds: ReadonlySet<string>;
  readonly turnCopyTextByTerminalId: ReadonlyMap<string, string>;
  readonly compactionLabelsByEntryId: ReadonlyMap<string, { title: string; compacting: string }>;
  readonly unsettledTurnId: RunId | null;
  readonly copiedRowId: string | null;
  readonly canEditPending: boolean;
  readonly expandedWorkRows: Record<string, boolean>;
  readonly disclosureLayout: DisclosureLayout | null;
  readonly iconSubtleColor: ColorValue;
  readonly turnThreadTargets: ReturnType<typeof useThreadFeedRowLookups>["turnThreadTargets"];
  readonly turnArtifacts: ReturnType<typeof useThreadFeedRowLookups>["turnArtifacts"];
  readonly listAppearanceData: object;
  readonly setupDetails: ReturnType<typeof useSetupDetails>;
  readonly feedEntryProps: FeedEntryRenderProps;
} & Pick<
  ReturnType<typeof deriveThreadFeedSetupRows>,
  "setupAnchorIndex" | "setupFoldRowId" | "finishedSetupDetails" | "setupPresentation"
>;

/**
 * One feed row inside its wrappers: disclosure motion, gallery scope, media visibility, message
 * frame and row isolation, with the worktree setup card under the first prompt.
 */
export function renderThreadFeedRow(
  info: { item: ThreadFeedRow; index: number },
  row: ThreadFeedRowContext,
) {
  const {
    props,
    failedRunIds,
    terminalAssistantMessageIds,
    turnCopyTextByTerminalId,
    compactionLabelsByEntryId,
    unsettledTurnId,
    copiedRowId,
    canEditPending,
    expandedWorkRows,
    disclosureLayout,
    iconSubtleColor,
    turnThreadTargets,
    turnArtifacts,
    listAppearanceData,
    setupAnchorIndex,
    setupFoldRowId,
    finishedSetupDetails,
    setupPresentation,
    setupDetails,
    feedEntryProps,
  } = row;
    const rowIsolation = deriveIsolatedFeedRowProps(info.item, {
      failedRunIds,
      terminalAssistantMessageIds,
      turnCopyTextByTerminalId,
      compactionLabelsByEntryId,
      unsettledTurnId,
      copiedRowId,
      dispatchingMessageId: props.dispatchingMessageId,
      canEditPending,
      expandedWorkRows,
    });
    return (
      <DisclosureRow
        key={info.item.id}
        itemKey={info.item.id}
        index={info.index}
        layout={disclosureLayout}
      >
        <MessageImageGalleryScope
          entry={info.item}
          environmentId={props.environmentId}
          threadId={props.threadId}
          workspaceRoot={props.workspaceRoot}
        >
          <ThreadMediaVisibility trackSizeVisible={rowTracksWidgetSizeVisible(info.item)}>
            <ThreadFeedMessageFrame
              entry={info.item}
              environmentId={props.environmentId}
              threadId={props.threadId}
              iconColor={iconSubtleColor}
            >
              <TurnThreadTargetsContext value={turnThreadTargets}>
                <TurnArtifactsContext value={turnArtifacts}>
                <FeedEntryShimmerContext value={info.index}>
                  <IsolatedFeedEntry
                    entry={info.item}
                    index={info.index}
                    appearanceKey={listAppearanceData}
                    isFailedRun={rowIsolation.isFailedRun}
                    isTerminalAssistantMessage={rowIsolation.isTerminalAssistantMessage}
                    turnCopyText={rowIsolation.turnCopyText}
                    compactionLabelTitle={rowIsolation.compactionLabelTitle}
                    compactionLabelCompacting={rowIsolation.compactionLabelCompacting}
                    isUnsettledTurn={rowIsolation.isUnsettledTurn}
                    copiedRowId={rowIsolation.copiedRowId}
                    isDispatchingPending={rowIsolation.isDispatchingPending}
                    canEditPending={rowIsolation.canEditPending}
                    rowExpandedKey={rowIsolation.rowExpandedKey}
                    render={() =>
                      renderFeedEntry(info, feedEntryProps)
                  }
                />
              </FeedEntryShimmerContext>
              </TurnArtifactsContext>
              </TurnThreadTargetsContext>
          </ThreadFeedMessageFrame>
          {props.worktreeSetup && info.index === setupAnchorIndex ? (
            <WorktreeSetupCard
              key={props.threadId}
              {...props.worktreeSetup}
              detailsOpen={setupDetails.isOpen}
              onOpenDetails={setupDetails.open}
              foldAvailable={setupFoldRowId !== null}
            />
          ) : finishedSetupDetails && info.index === setupAnchorIndex ? (
            <WorktreeSetupDetailsLink onOpen={setupDetails.open} />
          ) : setupPresentation === "preparing" && info.index === setupAnchorIndex ? (
            <WorktreePreparingHeader />
          ) : null}
        </ThreadMediaVisibility>
      </MessageImageGalleryScope>
    </DisclosureRow>
    );
}

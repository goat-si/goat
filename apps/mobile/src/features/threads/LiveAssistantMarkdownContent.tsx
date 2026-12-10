import type {
  EnvironmentId,
  OrchestrationV2ProjectedTurnItem,
  ScopedThreadRef,
} from "@goat/contracts";
import type { CodexArtifactTemplate } from "@goat2/client/codex-artifact-templates";
import { memo } from "react";

import { renderAssistantCitationsAsText } from "@goat/shared/assistantCitations";
import { Platform, View } from "react-native";

import { hasWideMarkdownBlock } from "../../lib/wideMarkdownBlocks";
import type {
  MarkdownImageRenderer,
  SelectableMarkdownSkill,
} from "../../native/SelectableMarkdownText";
import { useAssistantMessageText } from "../../state/entities";
import type { MarkdownLinkHandlers, MarkdownStyleSet } from "./AssistantMarkdownBlocks";
import { AssistantMarkdownContent } from "./AssistantMarkdownContent";

const WIDE_MARKDOWN_BLOCK_OPTIONS = {
  includeBlockquotes: Platform.OS === "ios",
  includeOrderedLists: Platform.OS === "android",
} as const;

/**
 * Leaf subscriber for a single streaming assistant message. While the timeline holds
 * steady across streamed assistant text deltas, only this row re-renders as tokens arrive.
 */
export const LiveAssistantMarkdownContent = memo(function LiveAssistantMarkdownContent(props: {
  readonly detailRef: ScopedThreadRef | null;
  readonly projectedItem: OrchestrationV2ProjectedTurnItem | undefined;
  readonly fallbackText: string;
  readonly streaming?: boolean | undefined;
  readonly environmentId: EnvironmentId;
  readonly markdownStyles: MarkdownStyleSet;
  readonly linkHandlers: MarkdownLinkHandlers;
  readonly onUseArtifactTemplate?: ((template: CodexArtifactTemplate) => void) | undefined;
  readonly renderImage: MarkdownImageRenderer;
  readonly skills?: ReadonlyArray<SelectableMarkdownSkill> | undefined;
}) {
  const liveText = useAssistantMessageText(
    props.streaming ? props.detailRef : null,
    props.projectedItem,
  );
  const renderedText = renderAssistantCitationsAsText(liveText ?? props.fallbackText);
  if (renderedText.trim().length === 0) {
    return null;
  }
  const hasWideBlock = hasWideMarkdownBlock(renderedText, WIDE_MARKDOWN_BLOCK_OPTIONS);
  return (
    <View className={hasWideBlock ? "w-full" : undefined}>
      <AssistantMarkdownContent
        markdown={renderedText}
        streaming={props.streaming}
        environmentId={props.environmentId}
        markdownStyles={props.markdownStyles}
        linkHandlers={props.linkHandlers}
        onUseArtifactTemplate={props.onUseArtifactTemplate}
        renderImage={props.renderImage}
        skills={props.skills}
      />
    </View>
  );
});

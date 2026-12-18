import type {
  EnvironmentId,
  OrchestrationV2ProjectedTurnItem,
  ScopedThreadRef,
} from "@goat2/contracts";
import type { CodexArtifactTemplate } from "@goat2/client/codex-artifact-templates";
import { memo, useMemo } from "react";

import { renderAssistantCitationsAsText } from "@goat2/shared/assistantCitations";
import { Platform, View } from "react-native";

import {
  isSuppressedMobileAssistantMessage,
  sanitizeMobileAssistantText,
} from "../../lib/mobileInternalTurnNotice";
import { markdownReferenceDefinitions } from "../../lib/markdownDocument";
import { hasWideMarkdownBlock } from "../../lib/wideMarkdownBlocks";
import type {
  MarkdownImageRenderer,
  SelectableMarkdownSkill,
} from "../../native/SelectableMarkdownText";
import { useAssistantMessageText } from "../../state/entities";
import type { MarkdownLinkHandlers, MarkdownStyleSet } from "./AssistantMarkdownBlocks";
import { AssistantMarkdownContent } from "./AssistantMarkdownContent";
import { splitStreamingMarkdown } from "./streamingMarkdownChunks";

const WIDE_MARKDOWN_BLOCK_OPTIONS = {
  includeBlockquotes: Platform.OS === "ios",
  includeOrderedLists: Platform.OS === "android",
} as const;

/** EXPO_PUBLIC_GOAT_MOBILE_STREAMING_CHUNKS=0 renders a streaming reply as one document again. */
export const STREAMING_MARKDOWN_CHUNKS_ENABLED =
  process.env.EXPO_PUBLIC_GOAT_MOBILE_STREAMING_CHUNKS !== "0";

const NO_DEFINITIONS: ReadonlyArray<string> = [];
const NO_CHUNKS: ReadonlyArray<string> = [];
const MAX_CACHED_CHUNK_DEFINITIONS = 64;
const chunkDefinitions = new Map<string, ReadonlyArray<string>>();

// A settled chunk never changes, so its definitions are read once.
function settledChunkDefinitions(chunk: string): ReadonlyArray<string> {
  if (!chunk.includes("]:")) return NO_DEFINITIONS;
  const cached = chunkDefinitions.get(chunk);
  if (cached !== undefined) return cached;
  const definitions = markdownReferenceDefinitions(chunk);
  chunkDefinitions.set(chunk, definitions);
  if (chunkDefinitions.size > MAX_CACHED_CHUNK_DEFINITIONS) {
    const oldest = chunkDefinitions.keys().next().value;
    if (oldest !== undefined) chunkDefinitions.delete(oldest);
  }
  return definitions;
}

/**
 * Leaf subscriber for a single streaming assistant message. While the timeline holds
 * steady across streamed assistant text deltas, only this row re-renders as tokens arrive.
 * While it streams, settled chunks of the reply keep their props, so only the last chunk
 * re-parses and re-lays out per delta; the finished reply renders as one document.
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
  const rawText = liveText ?? props.fallbackText;
  const effectiveText = isSuppressedMobileAssistantMessage(rawText, props.streaming === true)
    ? ""
    : sanitizeMobileAssistantText(rawText);
  const renderedText = renderAssistantCitationsAsText(effectiveText);
  const chunks = useMemo(
    () =>
      props.streaming === true && STREAMING_MARKDOWN_CHUNKS_ENABLED
        ? splitStreamingMarkdown(renderedText)
        : null,
    [renderedText, props.streaming],
  );
  // Joined so a new delta that adds no definition keeps the same array, and the settled chunks stay memoized.
  const definitionsKey = useMemo(() => {
    if (chunks === null || chunks.settled.length === 0) return "";
    const definitions = chunks.settled.flatMap(settledChunkDefinitions);
    if (chunks.tail.includes("]:")) definitions.push(...markdownReferenceDefinitions(chunks.tail));
    return [...new Set(definitions)].join("\n");
  }, [chunks]);
  const definitions = useMemo(
    () => (definitionsKey === "" ? NO_DEFINITIONS : definitionsKey.split("\n")),
    [definitionsKey],
  );
  if (renderedText.trim().length === 0) {
    return null;
  }
  const hasWideBlock = hasWideMarkdownBlock(renderedText, WIDE_MARKDOWN_BLOCK_OPTIONS);
  const shared = {
    environmentId: props.environmentId,
    markdownStyles: props.markdownStyles,
    linkHandlers: props.linkHandlers,
    onUseArtifactTemplate: props.onUseArtifactTemplate,
    renderImage: props.renderImage,
    skills: props.skills,
  };
  const chunked = chunks !== null && chunks.settled.length > 0;
  // One tree shape in every state, so the tail keeps its native view as chunks settle and when streaming ends.
  return (
    <View className={hasWideBlock ? "w-full" : undefined}>
      {(chunked ? chunks.settled : NO_CHUNKS).map((chunk, index) => (
        <AssistantMarkdownContent
          key={`chunk:${index}`}
          markdown={chunk}
          streaming={false}
          definitions={definitions}
          {...shared}
        />
      ))}
      <AssistantMarkdownContent
        key="tail"
        markdown={chunked ? chunks.tail : renderedText}
        streaming={props.streaming}
        definitions={chunked ? definitions : undefined}
        {...shared}
      />
    </View>
  );
});

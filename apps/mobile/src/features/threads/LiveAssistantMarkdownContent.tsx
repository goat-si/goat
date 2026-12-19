import type {
  EnvironmentId,
  OrchestrationV2ProjectedTurnItem,
  ScopedThreadRef,
} from "@goat2/contracts";
import type { CodexArtifactTemplate } from "@goat2/client/codex-artifact-templates";
import { memo, useMemo, useState } from "react";

import { renderAssistantCitationsAsText } from "@goat2/shared/assistantCitations";
import { Platform, View } from "react-native";

import {
  isSuppressedMobileAssistantMessage,
  sanitizeMobileAssistantText,
} from "../../lib/mobileInternalTurnNotice";
import { markdownReferenceDefinitions } from "../../lib/markdownDocument";
import { registerMemoryWarningEviction } from "../../lib/memoryWarningHooks";
import { hasWideMarkdownBlock } from "../../lib/wideMarkdownBlocks";
import type {
  MarkdownImageRenderer,
  SelectableMarkdownSkill,
} from "../../native/SelectableMarkdownText";
import { useAssistantMessageText } from "../../state/entities";
import type { MarkdownLinkHandlers, MarkdownStyleSet } from "./AssistantMarkdownBlocks";
import { AssistantMarkdownContent } from "./AssistantMarkdownContent";
import { spendAssistantMarkdownGenUi } from "./assistantMarkdownGenUi";
import { GENUI_MESSAGE_BUDGET, type GenUiBudget } from "./liveVisualBlocks";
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
const MAX_CACHED_CHUNK_ENTRIES = 64;
// A settled chunk's GenUI spend, by chunk and the budget it started with (both fixed once settled).
const chunkGenUiBudgets = new Map<string, GenUiBudget>();

function budgetAfterChunk(chunk: string, budget: GenUiBudget): GenUiBudget {
  const key = `${budget.cards}:${budget.bytes}:${chunk}`;
  const cached = chunkGenUiBudgets.get(key);
  if (cached) return cached;
  const after = spendAssistantMarkdownGenUi(chunk, false, budget);
  chunkGenUiBudgets.set(key, after);
  if (chunkGenUiBudgets.size > MAX_CACHED_CHUNK_ENTRIES) {
    const oldest = chunkGenUiBudgets.keys().next().value;
    if (oldest !== undefined) chunkGenUiBudgets.delete(oldest);
  }
  return after;
}

const chunkDefinitions = new Map<string, ReadonlyArray<string>>();
const chunkWideBlocks = new Map<string, boolean>();

registerMemoryWarningEviction(() => {
  chunkDefinitions.clear();
  chunkWideBlocks.clear();
  chunkGenUiBudgets.clear();
});

// A settled chunk never changes, so its definitions are read once.
function settledChunkDefinitions(chunk: string): ReadonlyArray<string> {
  if (!chunk.includes("]:")) return NO_DEFINITIONS;
  const cached = chunkDefinitions.get(chunk);
  if (cached !== undefined) return cached;
  const definitions = markdownReferenceDefinitions(chunk);
  chunkDefinitions.set(chunk, definitions);
  if (chunkDefinitions.size > MAX_CACHED_CHUNK_ENTRIES) {
    const oldest = chunkDefinitions.keys().next().value;
    if (oldest !== undefined) chunkDefinitions.delete(oldest);
  }
  return definitions;
}

function settledChunkHasWideBlock(chunk: string): boolean {
  const cached = chunkWideBlocks.get(chunk);
  if (cached !== undefined) return cached;
  const wide = hasWideMarkdownBlock(chunk, WIDE_MARKDOWN_BLOCK_OPTIONS);
  chunkWideBlocks.set(chunk, wide);
  if (chunkWideBlocks.size > MAX_CACHED_CHUNK_ENTRIES) {
    const oldest = chunkWideBlocks.keys().next().value;
    if (oldest !== undefined) chunkWideBlocks.delete(oldest);
  }
  return wide;
}

interface RetainedStreamingChunks {
  readonly settled: ReadonlyArray<string>;
  readonly settledLength: number;
  readonly settledPrefix: string;
}

/**
 * Leaf subscriber for a single streaming assistant message. While the timeline holds
 * steady across streamed assistant text deltas, only this row re-renders as tokens arrive.
 * While it streams, settled chunks of the reply keep their props, so only the last chunk
 * re-parses and re-lays out per delta; once streaming ends, already-settled chunks stay
 * mounted so stream completion never unmounts and re-parses the full document.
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
  const isStreaming = props.streaming === true;
  const renderedText = useMemo(() => {
    const effectiveText = isSuppressedMobileAssistantMessage(rawText, isStreaming)
      ? ""
      : sanitizeMobileAssistantText(rawText);
    return renderAssistantCitationsAsText(effectiveText);
  }, [rawText, isStreaming]);
  const [retainedChunks, setRetainedChunks] = useState<RetainedStreamingChunks | null>(null);
  const liveChunks = useMemo(
    () =>
      props.streaming === true && STREAMING_MARKDOWN_CHUNKS_ENABLED
        ? splitStreamingMarkdown(renderedText)
        : null,
    [renderedText, props.streaming],
  );
  if (liveChunks !== null && liveChunks.settled.length > 0) {
    if (
      retainedChunks === null ||
      retainedChunks.settled !== liveChunks.settled ||
      retainedChunks.settledLength !== liveChunks.settledLength
    ) {
      setRetainedChunks({
        settled: liveChunks.settled,
        settledLength: liveChunks.settledLength,
        settledPrefix: renderedText.slice(0, liveChunks.settledLength),
      });
    }
  } else if (props.streaming === true && retainedChunks !== null) {
    setRetainedChunks(null);
  } else if (
    props.streaming !== true &&
    retainedChunks !== null &&
    (renderedText.includes("[^") || !renderedText.startsWith(retainedChunks.settledPrefix))
  ) {
    setRetainedChunks(null);
  }

  const chunks = useMemo(() => {
    if (liveChunks !== null) return liveChunks;
    if (
      retainedChunks !== null &&
      STREAMING_MARKDOWN_CHUNKS_ENABLED &&
      !renderedText.includes("[^") &&
      renderedText.startsWith(retainedChunks.settledPrefix)
    ) {
      return {
        settled: retainedChunks.settled,
        settledLength: retainedChunks.settledLength,
        tail: renderedText.slice(retainedChunks.settledLength),
      };
    }
    return null;
  }, [liveChunks, retainedChunks, renderedText]);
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
  const settledChunks = chunks !== null && chunks.settled.length > 0 ? chunks.settled : null;
  const settledHasWideBlock = useMemo(
    () => (settledChunks !== null ? settledChunks.some(settledChunkHasWideBlock) : false),
    [settledChunks],
  );
  const tailText = settledChunks !== null && chunks !== null ? chunks.tail : renderedText;
  const hasWideBlock = useMemo(
    () => settledHasWideBlock || hasWideMarkdownBlock(tailText, WIDE_MARKDOWN_BLOCK_OPTIONS),
    [settledHasWideBlock, tailText],
  );
  if (renderedText.trim().length === 0) {
    return null;
  }
  const shared = {
    environmentId: props.environmentId,
    markdownStyles: props.markdownStyles,
    linkHandlers: props.linkHandlers,
    onUseArtifactTemplate: props.onUseArtifactTemplate,
    renderImage: props.renderImage,
    skills: props.skills,
  };
  const chunked = settledChunks !== null;
  // One message budget across the chunks, in order: each chunk gets what the earlier ones left.
  const chunkBudgets: GenUiBudget[] = [];
  let remaining = GENUI_MESSAGE_BUDGET;
  for (const chunk of settledChunks ?? NO_CHUNKS) {
    chunkBudgets.push(remaining);
    remaining = budgetAfterChunk(chunk, remaining);
  }
  // One tree shape in every state, so the tail keeps its native view as chunks settle and when streaming ends.
  return (
    <View className={hasWideBlock ? "w-full" : undefined}>
      {(settledChunks ?? NO_CHUNKS).map((chunk, index) => (
        <AssistantMarkdownContent
          key={`chunk:${index}`}
          markdown={chunk}
          streaming={false}
          definitions={definitions}
          genUiCards={chunkBudgets[index]?.cards}
          genUiBytes={chunkBudgets[index]?.bytes}
          {...shared}
        />
      ))}
      <AssistantMarkdownContent
        key="tail"
        markdown={tailText}
        streaming={props.streaming}
        definitions={chunked ? definitions : undefined}
        genUiCards={chunked ? remaining.cards : undefined}
        genUiBytes={chunked ? remaining.bytes : undefined}
        {...shared}
      />
    </View>
  );
});

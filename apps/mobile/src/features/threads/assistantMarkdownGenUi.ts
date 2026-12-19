// The reply's markdown split into folds, artifact templates and live visual segments, with one GenUI
// budget spent in document order. Pure (no React Native), so counting and rendering share it.
import { splitCodexArtifactTemplateMarkdown } from "@goat2/shared/codexMarkdownDirectives";

import { splitMarkdownDetails } from "../../lib/markdownDetails";
import {
  genUiBudgetAfter,
  splitLiveVisualBlocks,
  type GenUiBudget,
  type LiveVisualBlockSegment,
} from "./liveVisualBlocks";

export type AssistantMarkdownSegment =
  | Extract<
      ReturnType<typeof splitCodexArtifactTemplateMarkdown>[number],
      { readonly kind: "artifact-template" }
    >
  | LiveVisualBlockSegment;

/** Folds counted inside folds at most this deep; a deeper fold spends whatever budget is left. */
export const MAX_GENUI_FOLD_DEPTH = 8;
const NO_GENUI_BUDGET: GenUiBudget = { cards: 0, bytes: 0 };

// Folds split first, so an artifact card inside a fold stays inside it.
/**
 * The reply's blocks with its GenUI budget spent in document order across artifact-template splits and
 * details folds (each fold gets what came before it left), and the budget left after them. A fold's
 * spend is counted by this same split of its body, so counting and rendering never disagree. Past
 * MAX_GENUI_FOLD_DEPTH nested folds the count stops: that fold keeps what is left and everything after
 * it gets nothing, so the reply's cap still holds without recursing through a hostile nesting. Pure,
 * outside render, for the React Compiler.
 */
export function splitAssistantMarkdownBlocks(
  markdown: string,
  streaming: boolean,
  initialBudget: GenUiBudget,
  depth = 0,
) {
  let remaining = initialBudget;
  const blocks = splitMarkdownDetails(markdown).map((block) => {
    if (block.kind === "details") {
      const budget = remaining;
      remaining =
        depth >= MAX_GENUI_FOLD_DEPTH
          ? NO_GENUI_BUDGET
          : splitAssistantMarkdownBlocks(block.body, streaming, budget, depth + 1).remaining;
      return { ...block, genUiBudget: budget };
    }
    return {
      ...block,
      segments: splitCodexArtifactTemplateMarkdown(block.markdown).flatMap<AssistantMarkdownSegment>(
        (segment) => {
          if (segment.kind === "artifact-template") {
            return [segment];
          }
          const budget = remaining;
          remaining = genUiBudgetAfter(segment.markdown, budget, streaming);
          return splitLiveVisualBlocks(segment.markdown, streaming, budget).map(
            (piece): LiveVisualBlockSegment => ({
              ...piece,
              sourceOffset: segment.sourceOffset + piece.sourceOffset,
            }),
          );
        },
      ),
    };
  });
  return { blocks, remaining };
}

/** The GenUI budget left after rendering `markdown` as one piece (chunks of a streaming reply). */
export function spendAssistantMarkdownGenUi(
  markdown: string,
  streaming: boolean,
  budget: GenUiBudget,
): GenUiBudget {
  return splitAssistantMarkdownBlocks(markdown, streaming, budget).remaining;
}

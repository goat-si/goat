import { githubHeadingSlug } from "./markdownFragments";
import { stripInlineMarks } from "@goat2/client/inline-mark-text";
import {
  leadingRunEnd,
  trailingRunStart,
  type LinearScanMeter,
} from "@goat2/client/linear-text";

// Raw HTML, container directives and display math span lines forward without changing earlier blocks.
const TAIL_SPANNING_SYNTAX = /^ {0,3}(?:<[A-Za-z!?/]|:::|\$\$)/;
const FENCE_PATTERN = /^ {0,3}(`{3,}(?![^`\n]*`)|~{3,})/;
// After a blank line these still continue the previous block: a list item or indented content.
const CONTINUATION_PATTERN = /^(?:[ \t]|(?:[-*+]|\d{1,9}[.)])(?:[ \t]|$))/;
// Claude insight fences render as one callout, so they stay in one block until the closing rule.
const INSIGHT_OPEN_PATTERN = /^( {0,3})(`?)★ Insight[ \t]+─{3,}\2[ \t]*$/u;
const INSIGHT_CLOSE_PATTERN = /^( {0,3})(`?)─{3,}\2[ \t]*$/u;
// Setext headings may span a paragraph and containers, so leave their parsing to the renderer.
const SETEXT_UNDERLINE_PATTERN =
  /^(?:[ \t]*(?:>|[-*+](?=[ \t])|\d{1,9}[.)](?=[ \t])))*[ \t]*(?:=+|-+)[ \t]*$/;

export const EMPTY_FINISHED_MARKDOWN_BLOCKS: readonly string[] = Object.freeze([]);

export interface AtxHeadingMatch {
  readonly full: string;
  readonly headingText: string | undefined;
  readonly index: 0;
}

export interface StreamingMarkdownBlocksResult {
  readonly blocks: string[];
  readonly finishedBlocks: readonly string[];
}

interface FinishedBlocksClassification {
  readonly prefixText: string;
  readonly hasReferenceCandidate: boolean;
  readonly hasFootnoteCandidate: boolean;
  readonly headingKeys: ReadonlySet<string>;
}

const finishedBlocksClassificationCache = new WeakMap<
  readonly string[],
  FinishedBlocksClassification
>();

/** `]:` may define a link that an earlier block uses. The bracket of `:mark[Key]: value` never does. */
function mayDefineReference(text: string): boolean {
  return text.includes("]:") && stripInlineMarks(text).includes("]:");
}

function isHorizontalSpace(ch: string): boolean {
  return ch === " " || ch === "\t";
}

function isDigit(ch: string): boolean {
  return ch >= "0" && ch <= "9";
}

/**
 * Linear replacement for ATX_HEADING_PATTERN. Container prefixes and heading text each move
 * forward once; trailing spaces and a possible closing hash run are then located backwards.
 */
export function matchAtxHeading(line: string, meter?: LinearScanMeter): AtxHeadingMatch | null {
  let position = 0;
  while (position < line.length) {
    position = leadingRunEnd(line, " \t", position, meter);
    const ch = line.charAt(position);
    if (ch === ">") {
      position += 1;
      continue;
    }
    if (
      (ch === "-" || ch === "*" || ch === "+") &&
      isHorizontalSpace(line.charAt(position + 1))
    ) {
      position += 1;
      continue;
    }
    if (isDigit(ch)) {
      const digitStart = position;
      while (position < line.length && isDigit(line.charAt(position))) {
        if (meter) meter.steps += 1;
        position += 1;
      }
      if (
        position - digitStart > 9 ||
        (line.charAt(position) !== "." && line.charAt(position) !== ")") ||
        !isHorizontalSpace(line.charAt(position + 1))
      ) {
        return null;
      }
      position += 1;
      continue;
    }
    break;
  }
  position = leadingRunEnd(line, " \t", position, meter);
  const hashStart = position;
  while (position < line.length && position - hashStart < 6 && line.charAt(position) === "#") {
    if (meter) meter.steps += 1;
    position += 1;
  }
  if (position === hashStart || line.charAt(position) === "#") return null;
  if (position === line.length) return { full: line, headingText: undefined, index: 0 };
  if (!isHorizontalSpace(line.charAt(position))) return null;

  for (let i = position; i < line.length; i += 1) {
    if (meter) meter.steps += 1;
    const ch = line.charAt(i);
    if (ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029") return null;
  }
  const contentStart = leadingRunEnd(line, " \t", position, meter);
  const trailingStart = trailingRunStart(line, " \t", meter);
  let contentEnd = Math.max(contentStart, trailingStart);
  if (line.charAt(trailingStart - 1) === "#") {
    let hashRunStart = trailingStart - 1;
    while (hashRunStart > 0 && line.charAt(hashRunStart - 1) === "#") {
      if (meter) meter.steps += 1;
      hashRunStart -= 1;
    }
    let closingStart = hashRunStart;
    while (closingStart > 0 && isHorizontalSpace(line.charAt(closingStart - 1))) {
      if (meter) meter.steps += 1;
      closingStart -= 1;
    }
    if (closingStart >= contentStart && closingStart < hashRunStart) contentEnd = closingStart;
  }
  return { full: line, headingText: line.slice(contentStart, contentEnd), index: 0 };
}

function classifyFinishedBlocks(
  finishedBlocks: readonly string[],
): FinishedBlocksClassification {
  const cached = finishedBlocksClassificationCache.get(finishedBlocks);
  if (cached !== undefined) return cached;

  const headingKeys = new Set<string>();
  let hasReferenceCandidate = false;
  let hasFootnoteCandidate = false;

  for (const block of finishedBlocks) {
    if (block.includes("[")) hasReferenceCandidate = true;
    if (block.includes("[^")) hasFootnoteCandidate = true;
    let fence: string | null = null;
    for (const line of block.split("\n")) {
      const opener = FENCE_PATTERN.exec(line)?.[1];
      if (fence !== null) {
        if (
          opener &&
          opener[0] === fence[0] &&
          opener.length >= fence.length &&
          line.trim() === opener
        ) {
          fence = null;
        }
        continue;
      }
      if (opener) {
        fence = opener;
        continue;
      }
      const headingText = matchAtxHeading(line)?.headingText;
      if (headingText !== undefined && !/[`*_~[\]<&\\!$]|:(?!\s|$)/.test(headingText)) {
        const key = githubHeadingSlug(headingText);
        if (key) headingKeys.add(key);
      }
    }
  }

  const classification: FinishedBlocksClassification = {
    prefixText: finishedBlocks.join(""),
    hasReferenceCandidate,
    hasFootnoteCandidate,
    headingKeys,
  };
  finishedBlocksClassificationCache.set(finishedBlocks, classification);
  return classification;
}

/**
 * Splits Markdown at blank lines that close every open block, reusing already-finalized prefix
 * blocks cached by array identity in a WeakMap. Non-retroactive tail syntax (`$$`, `<tag`, `:::`,
 * or duplicate/ambiguous tail headings) stops splitting at the open tail block rather than
 * collapsing finalized prefix blocks N -> 1. Genuinely retroactive reference definitions (`]:`)
 * or footnotes (`[^`) that can affect earlier finalized blocks safely fall back to null.
 */
export function splitStreamingMarkdownBlocks(
  text: string,
  previousFinishedBlocks: readonly string[] = EMPTY_FINISHED_MARKDOWN_BLOCKS,
): StreamingMarkdownBlocksResult | null {
  // remark-parse strips a leading BOM before recognizing the first heading.
  if (text.startsWith("\ufeff") || text.includes("\r")) return null;

  const blocks: string[] = [];
  let blockStart = 0;
  let lineStart = 0;
  let reusedPrefixCount = 0;
  let hasReferenceCandidate = false;
  let hasFootnoteCandidate = false;
  const finishedHeadingKeys = new Set<string>();

  if (previousFinishedBlocks.length > 0) {
    const classification = classifyFinishedBlocks(previousFinishedBlocks);
    if (text.startsWith(classification.prefixText)) {
      blocks.push(...previousFinishedBlocks);
      blockStart = classification.prefixText.length;
      lineStart = blockStart;
      reusedPrefixCount = previousFinishedBlocks.length;
      hasReferenceCandidate = classification.hasReferenceCandidate;
      hasFootnoteCandidate = classification.hasFootnoteCandidate;
      for (const key of classification.headingKeys) finishedHeadingKeys.add(key);
    }
  }

  const tailHeadingKeys = new Set<string>();
  let fence: string | null = null;
  let fenceIndent = 0;
  let afterBlankLine = false;
  let insightIndent: string | null = null;
  // Only a line right after paragraph text can underline it; elsewhere "---" is a thematic break.
  let afterContentLine = false;

  const tailHasRetroactiveSyntax = (tail: string) =>
    (hasReferenceCandidate && mayDefineReference(tail)) ||
    (hasFootnoteCandidate && tail.includes("[^"));

  const buildResult = (tail: string): StreamingMarkdownBlocksResult => {
    const finishedCount = blocks.length;
    blocks.push(tail);
    if (finishedCount === 0) {
      return { blocks, finishedBlocks: EMPTY_FINISHED_MARKDOWN_BLOCKS };
    }
    if (reusedPrefixCount > 0 && finishedCount === reusedPrefixCount) {
      return { blocks, finishedBlocks: previousFinishedBlocks };
    }
    const nextFinishedBlocks = blocks.slice(0, finishedCount);
    finishedBlocksClassificationCache.set(nextFinishedBlocks, {
      prefixText: text.slice(0, blockStart),
      hasReferenceCandidate,
      hasFootnoteCandidate,
      headingKeys: new Set(finishedHeadingKeys),
    });
    return { blocks, finishedBlocks: nextFinishedBlocks };
  };

  const stopSplittingAtTail = (): StreamingMarkdownBlocksResult | null => {
    if (blocks.length === 0) return null;
    const tail = text.slice(blockStart);
    if (tailHasRetroactiveSyntax(tail)) return null;
    return buildResult(tail);
  };

  const needsWholeHeading = (headingText: string | undefined) => {
    if (headingText === undefined) return false;
    // Inline syntax and path/directive colons need the renderer before their slug is known.
    if (/[`*_~[\]<&\\!$]|:(?!\s|$)/.test(headingText)) return true;
    const key = githubHeadingSlug(headingText);
    if (!key) return false;
    if (finishedHeadingKeys.has(key) || tailHeadingKeys.has(key)) return true;
    tailHeadingKeys.add(key);
    return false;
  };
  const headingNeedsWholeDocument = (line: string, mayUnderline = true) =>
    (mayUnderline && SETEXT_UNDERLINE_PATTERN.test(line)) ||
    needsWholeHeading(matchAtxHeading(line)?.headingText);

  const scanText = blockStart === 0 ? text : text.slice(blockStart);
  for (const line of scanText.split("\n")) {
    const opener = FENCE_PATTERN.exec(line)?.[1];
    const mayUnderline = afterContentLine;
    afterContentLine = false;
    if (fence !== null) {
      // A line left of an indented fence may end the list item holding it, which isn't tracked.
      if (/\S/.test(line.slice(0, fenceIndent))) {
        return stopSplittingAtTail();
      }
      if (
        opener &&
        opener[0] === fence[0] &&
        opener.length >= fence.length &&
        line.trim() === opener
      ) {
        fence = null;
      }
    } else if (insightIndent !== null && INSIGHT_CLOSE_PATTERN.exec(line)?.[1] === insightIndent) {
      insightIndent = null;
      afterBlankLine = false;
    } else if (line.trim() === "") {
      afterBlankLine = true;
    } else {
      if (
        afterBlankLine &&
        insightIndent === null &&
        lineStart > blockStart &&
        !CONTINUATION_PATTERN.test(line)
      ) {
        const finishedBlock = text.slice(blockStart, lineStart);
        blocks.push(finishedBlock);
        if (finishedBlock.includes("[")) hasReferenceCandidate = true;
        if (finishedBlock.includes("[^")) hasFootnoteCandidate = true;
        for (const key of tailHeadingKeys) finishedHeadingKeys.add(key);
        tailHeadingKeys.clear();
        blockStart = lineStart;
      }
      afterBlankLine = false;
      if (
        mayDefineReference(line) ||
        line.includes("[^") ||
        TAIL_SPANNING_SYNTAX.test(line) ||
        headingNeedsWholeDocument(line, mayUnderline)
      ) {
        return stopSplittingAtTail();
      }
      afterContentLine = opener === undefined;
      if (insightIndent === null) insightIndent = INSIGHT_OPEN_PATTERN.exec(line)?.[1] ?? null;
      fence = opener ?? null;
      if (opener) fenceIndent = line.indexOf(opener);
    }
    lineStart += line.length + 1;
  }

  const tail = text.slice(blockStart);
  if (blocks.length > 0 && tailHasRetroactiveSyntax(tail)) return null;
  return buildResult(tail);
}

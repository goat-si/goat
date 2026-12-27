// Pure GOAT 2 <-> GOAT 1 turn capability context serialization, display extraction, and draft collapse.
// Bridges readable composer markdown (`[@Browser](capability:browser)`, `[@Computer](capability:computer-use)`,
// `[@Phone](capability:phone)`) with the canonical `<goat_context version="1">` provider envelope and
// sent-message context chips.
import {
  ComposerContextId,
  type CapabilityContextRecord,
  type TurnCapability,
  type UnknownContextRecord,
} from "@goat2/contracts";
import {
  formatComposerContextReference,
  projectComposerContextForProvider,
} from "../lib/composerContext/composerContextReferences.ts";
import { turnCapabilityContextRecord } from "../lib/composerContext/turnCapabilities.ts";
import {
  formatCapabilityChipMarkdown,
  type ComposerCapabilitySlug,
} from "./composerChipNodes.tsx";
import { DOT_LINE_TERMINATORS, parseFenceOpenerLine } from "@goat2/client/fence-opener";

const CONTEXT_ENVELOPE_OPEN = '<goat_context version="1">';
const CONTEXT_ENVELOPE_CLOSE = "</goat_context>";

const PHONE_CAPABILITY_CONTEXT_ID = ComposerContextId.make("capability_phone");
const PHONE_CAPABILITY_PROVIDER_MARKER = "[Capability: Phone; ref=capability_phone]";
const PHONE_CAPABILITY_CONTEXT_ENTRY =
  '<context kind="capability" id="capability_phone">\ncapability: phone\nUse GOAT\'s Phone Use tools (device.list/device.open and screen.phone() in goat_screen_run) to see and operate a connected phone, iOS Simulator, or Android emulator for this turn.\n</context>';

function phoneCapabilityContextRecord(): UnknownContextRecord {
  return {
    version: 1,
    kind: "phone-capability",
    contextId: PHONE_CAPABILITY_CONTEXT_ID,
    label: "Phone",
    payload: { capability: "phone" },
  };
}

const CAPABILITY_DRAFT_LINK_PATTERN =
  /(?<!!)(?:\[@Browser\]\(capability:browser\)|\[@Computer\]\(capability:computer-use\)|\[@Phone\]\(capability:phone\))/g;

const CAPABILITY_PROVIDER_MARKER_PATTERN =
  /\[Capability: [^[\];\n]*; ref=(capability_browser|capability_computer-use|capability_phone)\]/g;

const CAPABILITY_CONTEXT_LINK_PATTERN =
  /(?<!!)\[[^[\]\n]*\]\(goat-context:\/\/v1\/(?:capability|phone-capability)\/(capability_browser|capability_computer-use|capability_phone)\)/g;

const TRAILING_REVIEW_COMMENTS_ONLY =
  /^(?:\s*<review_comment\b[^>]*>[\s\S]*?<\/review_comment>\s*)*$/;

interface TextRange {
  readonly start: number;
  readonly end: number;
}

interface LineSpan {
  readonly start: number;
  readonly end: number;
  readonly content: string;
}

function splitLineSpans(text: string): LineSpan[] {
  const spans: LineSpan[] = [];
  let start = 0;
  for (let i = 0; i < text.length; i += 1) {
    if (text[i] === "\n") {
      const contentEnd = i > start && text[i - 1] === "\r" ? i - 1 : i;
      spans.push({ start, end: i + 1, content: text.slice(start, contentEnd) });
      start = i + 1;
    }
  }
  if (start <= text.length) {
    const contentEnd =
      text.length > start && text[text.length - 1] === "\r" ? text.length - 1 : text.length;
    spans.push({ start, end: text.length, content: text.slice(start, contentEnd) });
  }
  return spans;
}

const FENCE_CLOSER_LINE = /^[ \t>]*(`{3,}|~{3,})[ \t]*$/;

/** Finds closed fenced code blocks (``` or ~~~). Unclosed fences do not swallow later chips. */
function findClosedFencedCodeRanges(text: string): TextRange[] {
  if (!text.includes("```") && !text.includes("~~~")) return [];
  const lines = splitLineSpans(text);
  const ranges: TextRange[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (line === undefined) break;
    const openMatch = parseFenceOpenerLine(line.content, {
      indent: "quote-indent",
      forbiddenInInfo: DOT_LINE_TERMINATORS,
    });
    if (openMatch) {
      const fence = openMatch.fence;
      const info = openMatch.info;
      // CommonMark: backtick fence info strings may not contain backticks.
      if (fence[0] !== "`" || !info.includes("`")) {
        let closeIdx = -1;
        for (let j = i + 1; j < lines.length; j += 1) {
          const closeLine = lines[j];
          const closeMatch = closeLine === undefined ? null : FENCE_CLOSER_LINE.exec(closeLine.content);
          const closer = closeMatch?.[1];
          if (
            closer !== undefined &&
            closer[0] === fence[0] &&
            closer.length >= fence.length
          ) {
            closeIdx = j;
            break;
          }
        }
        if (closeIdx !== -1) {
          const closed = lines[closeIdx];
          if (closed !== undefined) {
            ranges.push({ start: line.start, end: closed.end });
            i = closeIdx + 1;
            continue;
          }
        }
      }
    }
    i += 1;
  }
  return ranges;
}

/** Applies `replaceSegment` to all inline segments outside backtick code spans. */
function replaceOutsideInlineCode(
  chunk: string,
  replaceSegment: (segment: string) => string,
): string {
  if (!chunk.includes("`")) return replaceSegment(chunk);
  const parts: string[] = [];
  let segStart = 0;
  let pos = 0;
  while (pos < chunk.length) {
    if (chunk[pos] !== "`") {
      pos += 1;
      continue;
    }
    let tickEnd = pos + 1;
    while (tickEnd < chunk.length && chunk[tickEnd] === "`") {
      tickEnd += 1;
    }
    const tickLen = tickEnd - pos;
    // Search for matching exact-length closing backtick run within the same paragraph.
    let search = tickEnd;
    let closeStart = -1;
    while (search < chunk.length) {
      if (
        chunk[search] === "\n" &&
        (chunk[search + 1] === "\n" ||
          (chunk[search + 1] === "\r" && chunk[search + 2] === "\n"))
      ) {
        break;
      }
      if (chunk[search] === "`") {
        let runEnd = search + 1;
        while (runEnd < chunk.length && chunk[runEnd] === "`") {
          runEnd += 1;
        }
        if (runEnd - search === tickLen) {
          closeStart = search;
          break;
        }
        search = runEnd;
        continue;
      }
      search += 1;
    }
    if (closeStart !== -1) {
      if (pos > segStart) {
        parts.push(replaceSegment(chunk.slice(segStart, pos)));
      }
      parts.push(chunk.slice(pos, closeStart + tickLen));
      pos = closeStart + tickLen;
      segStart = pos;
    } else {
      pos = tickEnd;
    }
  }
  if (segStart < chunk.length) {
    parts.push(replaceSegment(chunk.slice(segStart)));
  }
  return parts.join("");
}

/** Applies `replaceSegment` only outside closed fenced code blocks (``` / ~~~) and inline code spans. */
function replaceOutsideCode(
  text: string,
  replaceSegment: (segment: string) => string,
): string {
  const fences = findClosedFencedCodeRanges(text);
  if (fences.length === 0) {
    return replaceOutsideInlineCode(text, replaceSegment);
  }
  const parts: string[] = [];
  let cursor = 0;
  for (const fence of fences) {
    if (fence.start > cursor) {
      parts.push(replaceOutsideInlineCode(text.slice(cursor, fence.start), replaceSegment));
    }
    parts.push(text.slice(fence.start, fence.end));
    cursor = fence.end;
  }
  if (cursor < text.length) {
    parts.push(replaceOutsideInlineCode(text.slice(cursor), replaceSegment));
  }
  return parts.join("");
}

function capabilityForContextId(id: string): ComposerCapabilitySlug | null {
  if (id === "capability_browser") return "browser";
  if (id === "capability_computer-use") return "computer-use";
  if (id === "capability_phone") return "phone";
  return null;
}

/**
 * Expands composer capability markdown chips (`[@Browser](capability:browser)`,
 * `[@Computer](capability:computer-use)`, `[@Phone](capability:phone)`) outside fenced/inline code
 * into canonical inline markers + trailing `<goat_context version="1">` envelope.
 * Returns `text` unchanged when no capability chips appear outside code.
 */
export function expandCapabilityChipsForSend(text: string): string {
  if (!text.includes("](capability:")) return text;

  const seenCaps = new Set<TurnCapability>();
  const records: CapabilityContextRecord[] = [];
  let hasPhone = false;
  let matchCount = 0;

  const replaced = replaceOutsideCode(text, (segment) =>
    segment.replace(CAPABILITY_DRAFT_LINK_PATTERN, (fullMatch) => {
      matchCount += 1;
      if (fullMatch === "[@Phone](capability:phone)") {
        hasPhone = true;
        return PHONE_CAPABILITY_PROVIDER_MARKER;
      }
      const capability: TurnCapability =
        fullMatch === "[@Browser](capability:browser)" ? "browser" : "computer-use";
      const record = turnCapabilityContextRecord(capability);
      if (!seenCaps.has(capability)) {
        seenCaps.add(capability);
        records.push(record);
      }
      return formatComposerContextReference(record);
    }),
  );

  if (matchCount === 0) return text;
  if (records.length === 0 && hasPhone) {
    return `${replaced}\n\n${CONTEXT_ENVELOPE_OPEN}\n${PHONE_CAPABILITY_CONTEXT_ENTRY}\n${CONTEXT_ENVELOPE_CLOSE}`;
  }
  const projected = projectComposerContextForProvider({ text: replaced, records });
  if (!hasPhone) return projected;
  const closeIdx = projected.lastIndexOf(CONTEXT_ENVELOPE_CLOSE);
  if (closeIdx === -1) {
    return `${projected}\n\n${CONTEXT_ENVELOPE_OPEN}\n${PHONE_CAPABILITY_CONTEXT_ENTRY}\n${CONTEXT_ENVELOPE_CLOSE}`;
  }
  return `${projected.slice(0, closeIdx)}${PHONE_CAPABILITY_CONTEXT_ENTRY}\n${projected.slice(closeIdx)}`;
}

interface ParsedEnvelopeEntry {
  readonly raw: string;
  readonly recognizedCapabilityId:
    | "capability_browser"
    | "capability_computer-use"
    | "capability_phone"
    | null;
}

function parseEnvelopeEntries(inner: string): ParsedEnvelopeEntry[] | null {
  const entries: ParsedEnvelopeEntry[] = [];
  let pos = 0;
  while (pos < inner.length) {
    while (pos < inner.length && (inner[pos] === "\n" || inner[pos] === "\r")) {
      pos += 1;
    }
    if (pos >= inner.length) break;
    if (!inner.startsWith("<context ", pos)) return null;
    const tagEnd = inner.indexOf(">", pos);
    if (tagEnd === -1) return null;
    const header = inner.slice(pos, tagEnd + 1);
    const isSelfClosing = header.endsWith("/>");
    const kindMatch = /\bkind="([^"]*)"/.exec(header);
    const idMatch = /\bid="([^"]*)"/.exec(header);
    const kind = kindMatch?.[1] ?? "";
    const id = idMatch?.[1] ?? "";

    let entryEnd: number;
    if (isSelfClosing) {
      entryEnd = tagEnd + 1;
    } else {
      const closeTag = "</context>";
      const closeIdx = inner.indexOf(closeTag, tagEnd + 1);
      if (closeIdx === -1) return null;
      entryEnd = closeIdx + closeTag.length;
    }

    const recognizedCapabilityId =
      !isSelfClosing &&
      kind === "capability" &&
      (id === "capability_browser" ||
        id === "capability_computer-use" ||
        id === "capability_phone")
        ? id
        : null;

    entries.push({
      raw: inner.slice(pos, entryEnd),
      recognizedCapabilityId,
    });
    pos = entryEnd;
  }
  return entries.length > 0 ? entries : null;
}

export interface ExtractedCapabilityContext {
  readonly text: string;
  readonly records: ReadonlyArray<CapabilityContextRecord | UnknownContextRecord>;
}

/**
 * Extracts recognized GOAT 1 capability markers + `<goat_context version="1">` entries from a sent
 * message for clean timeline chip rendering, without touching plain prose, non-capability entries,
 * or literal XML blocks.
 */
export function extractCapabilityContextForDisplay(
  text: string,
): ExtractedCapabilityContext | null {
  if (!text.includes(CONTEXT_ENVELOPE_OPEN)) return null;

  const openIdx = text.lastIndexOf(CONTEXT_ENVELOPE_OPEN);
  if (openIdx === -1) return null;
  if (openIdx > 0 && text[openIdx - 1] !== "\n") return null;

  const closeIdx = text.indexOf(CONTEXT_ENVELOPE_CLOSE, openIdx + CONTEXT_ENVELOPE_OPEN.length);
  if (closeIdx === -1) return null;

  const afterClose = text.slice(closeIdx + CONTEXT_ENVELOPE_CLOSE.length);
  if (!TRAILING_REVIEW_COMMENTS_ONLY.test(afterClose)) return null;

  const innerRaw = text.slice(openIdx + CONTEXT_ENVELOPE_OPEN.length, closeIdx);
  if (!/^\r?\n/.test(innerRaw) || !/\r?\n$/.test(innerRaw)) return null;

  const parsedEntries = parseEnvelopeEntries(innerRaw);
  if (!parsedEntries) return null;

  const envelopeCapabilityIds = new Set<string>();
  for (const entry of parsedEntries) {
    if (entry.recognizedCapabilityId !== null) {
      envelopeCapabilityIds.add(entry.recognizedCapabilityId);
    }
  }
  if (envelopeCapabilityIds.size === 0) return null;

  // Strip the `\n\n` separator that `projectComposerContextForProvider` places before the envelope.
  let bodyEnd = openIdx;
  if (bodyEnd >= 2 && text[bodyEnd - 1] === "\n" && text[bodyEnd - 2] === "\n") {
    bodyEnd -= 2;
  } else if (
    bodyEnd >= 4 &&
    text.slice(bodyEnd - 4, bodyEnd) === "\r\n\r\n"
  ) {
    bodyEnd -= 4;
  } else if (bodyEnd >= 1 && text[bodyEnd - 1] === "\n") {
    bodyEnd -= 1;
  }
  const body = text.slice(0, bodyEnd);

  const matchedIds = new Set<string>();
  const seenCaps = new Set<ComposerCapabilitySlug>();
  const records: Array<CapabilityContextRecord | UnknownContextRecord> = [];

  const replacedBody = replaceOutsideCode(body, (segment) =>
    segment.replace(CAPABILITY_PROVIDER_MARKER_PATTERN, (fullMatch, id: string) => {
      if (!envelopeCapabilityIds.has(id)) return fullMatch;
      const capability = capabilityForContextId(id);
      if (!capability) return fullMatch;
      matchedIds.add(id);
      if (capability === "phone") {
        const record = phoneCapabilityContextRecord();
        if (!seenCaps.has(capability)) {
          seenCaps.add(capability);
          records.push(record);
        }
        return formatComposerContextReference(record);
      }
      const record = turnCapabilityContextRecord(capability);
      if (!seenCaps.has(capability)) {
        seenCaps.add(capability);
        records.push(record);
      }
      return formatComposerContextReference(record);
    }),
  );

  if (matchedIds.size === 0) return null;

  const remainingEntries = parsedEntries.filter(
    (entry) =>
      entry.recognizedCapabilityId === null || !matchedIds.has(entry.recognizedCapabilityId),
  );

  const trailingSuffix = afterClose.trim();
  let resultText = replacedBody;
  if (remainingEntries.length > 0) {
    const rebuiltEnvelope = `${CONTEXT_ENVELOPE_OPEN}\n${remainingEntries.map((e) => e.raw).join("\n")}\n${CONTEXT_ENVELOPE_CLOSE}`;
    resultText = resultText.length > 0 ? `${resultText}\n\n${rebuiltEnvelope}` : rebuiltEnvelope;
  }
  if (trailingSuffix.length > 0) {
    resultText = resultText.length > 0 ? `${resultText}\n\n${trailingSuffix}` : trailingSuffix;
  }

  return { text: resultText, records };
}

/**
 * Collapses projected capability messages (either provider `<goat_context>` format or display
 * `goat-context://v1/capability/...` links) back into editable composer draft markdown
 * (`[@Browser](capability:browser)` / `[@Computer](capability:computer-use)`).
 */
export function collapseCapabilityContextForDraft(text: string): string {
  const extracted = extractCapabilityContextForDisplay(text);
  const base = extracted ? extracted.text : text;
  if (
    !base.includes("](goat-context://v1/capability/") &&
    !base.includes("](goat-context://v1/phone-capability/")
  ) {
    return base;
  }

  return replaceOutsideCode(base, (segment) =>
    segment.replace(CAPABILITY_CONTEXT_LINK_PATTERN, (fullMatch, id: string) => {
      const capability = capabilityForContextId(id);
      if (!capability) return fullMatch;
      return formatCapabilityChipMarkdown(capability);
    }),
  );
}

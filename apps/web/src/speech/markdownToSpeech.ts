import type { WebLocale } from "../i18n/index.ts";
import { parseFenceOpenerLine } from "@goat2/client/fence-opener";
import {
  isSpeechTableSeparator,
  replaceSpeechAutolinks,
  replaceSpeechCodeSpans,
  replaceSpeechComments,
  replaceSpeechDisplayMath,
  replaceSpeechEmphasis,
  replaceSpeechFootnotes,
  replaceSpeechHtmlTags,
  replaceSpeechImages,
  replaceSpeechLinks,
  replaceSpeechReferenceLinks,
  replaceSpeechScriptStyles,
} from "./markdownSpeechLinear.ts";

export interface MarkdownToSpeechOptions {
  readonly codeBlockSummary?: (language: string | null) => string;
}

const LOCALE_TO_BCP47: Readonly<Record<WebLocale, string>> = {
  en: "en-US",
  de: "de-DE",
  es: "es-ES",
  fr: "fr-FR",
  ja: "ja-JP",
  ko: "ko-KR",
  "pt-BR": "pt-BR",
  ru: "ru-RU",
  zh: "zh-CN",
};

const FENCE_LANG_RE = /^([A-Za-z0-9_+.#-]*)/;
const HORIZONTAL_RULE = /^\s*(?:[-*_]\s*){3,}$/;
const HANGUL_RE = /[\uAC00-\uD7AF\u3130-\u318F]/g;
const KANA_RE = /[\u3040-\u30FF]/g;
const HAN_RE = /[\u4E00-\u9FFF]/g;
const CYRILLIC_RE = /[\u0400-\u04FF]/g;
const CJK_ANY_RE = /[\uAC00-\uD7AF\u3040-\u30FF\u4E00-\u9FFF]/g;
const CJK_TERMINATORS = new Set(["。", "！", "？", "；", "…"]);
const ASCII_TERMINATORS = new Set([".", "!", "?"]);

function defaultCodeBlockSummary(language: string | null): string {
  return language ? `Code block in ${language} omitted.` : "Code block omitted.";
}

export function cleanInlineMarkdown(line: string): string {
  // Preserve inline code spans (e.g. `Array<string>`, `<ReadAloudButton />`) before HTML/math/emphasis stripping.
  const codeSpans: string[] = [];
  const withPlaceholders = replaceSpeechCodeSpans(line, ({ captures }) => {
    const inner = captures[1] ?? "";
    const idx = codeSpans.push(inner.trim()) - 1;
    return `\uE000CODE${idx}\uE001`;
  });

  // Each linear scanner replaces the regex named in markdownSpeechLinear.ts, in the original pipeline order.
  let cleaned = replaceSpeechComments(withPlaceholders, () => " ");
  cleaned = replaceSpeechScriptStyles(cleaned, () => " ");
  cleaned = replaceSpeechImages(cleaned, ({ captures }) => captures[0] ?? "");
  cleaned = replaceSpeechLinks(cleaned, ({ captures }) => captures[0] ?? "");
  cleaned = replaceSpeechReferenceLinks(cleaned, ({ captures }) => captures[0] ?? "");
  cleaned = replaceSpeechAutolinks(cleaned, () => " ");
  // Bare URLs: omit noisy query/path strings
  cleaned = cleaned.replace(/\bhttps?:\/\/[^\s)]+/gi, " ");
  cleaned = replaceSpeechFootnotes(cleaned, () => "");
  // Inline math: keep currency ranges like "$10 to $20" intact while stripping "$x + y$" / "$\alpha$"
  cleaned = cleaned.replace(/\$(?!\s)([^$\n]+?)(?<!\s)\$(?!\d)/g, (match, inner: string) => {
    if (/^\d+(?:[.,]\d+)?\s+\S/.test(inner)) return match;
    return inner.replace(/\\[A-Za-z]+/g, " ");
  });
  cleaned = replaceSpeechHtmlTags(cleaned, () => " ");
  cleaned = replaceSpeechEmphasis(cleaned, ({ captures }) => captures[1] ?? "");
  cleaned = cleaned.replace(/(^|[\s(])(\*|_)([^*_\s][^*_]*?)\2(?=[\s).,!?;:]|$)/g, "$1$3");

  return cleaned
    .replace(/\uE000CODE(\d+)\uE001/g, (_match, rawIdx: string) => codeSpans[Number(rawIdx)] ?? "")
    .replace(/\s+/g, " ")
    .trim();
}

/** Converts assistant Markdown into calm, natural spoken prose without raw syntax or code noise. */
export function markdownToSpokenText(
  markdown: string,
  options?: MarkdownToSpeechOptions,
): string {
  if (!markdown.trim()) return "";
  const summarizeCode = options?.codeBlockSummary ?? defaultCodeBlockSummary;
  let withoutComments = replaceSpeechComments(markdown, () => "\n");
  withoutComments = replaceSpeechScriptStyles(withoutComments, () => "\n");
  withoutComments = replaceSpeechDisplayMath(withoutComments, () => " ");

  const lines = withoutComments.replace(/\r\n?/g, "\n").split("\n");
  const segments: string[] = [];
  let activeFenceChar: string | null = null;
  let activeFenceLen = 0;

  for (const rawLine of lines) {
    if (activeFenceChar !== null) {
      const trimmed = rawLine.trim();
      if (trimmed.startsWith(activeFenceChar)) {
        let runLen = 0;
        while (runLen < trimmed.length && trimmed[runLen] === activeFenceChar) {
          runLen += 1;
        }
        if (runLen >= activeFenceLen && trimmed.slice(runLen).trim() === "") {
          activeFenceChar = null;
          activeFenceLen = 0;
        }
      }
      continue;
    }

    const fenceMatch = parseFenceOpenerLine(rawLine, { indent: "whitespace", forbiddenInInfo: "\n" });
    if (fenceMatch) {
      const marker = fenceMatch.fence;
      const rest = fenceMatch.info;
      // CommonMark §4.5: backtick code fence info strings cannot contain backticks (avoids swallowing inline ```code```).
      const isBacktickWithInnerTicks = marker.startsWith("`") && rest.includes("`");
      if (!isBacktickWithInnerTicks) {
        const language = FENCE_LANG_RE.exec(rest.trim())?.[1]?.trim() || null;
        activeFenceChar = marker[0] ?? "`";
        activeFenceLen = marker.length;
        const summary = summarizeCode(language).trim();
        if (summary) segments.push(summary);
        continue;
      }
    }

    const trimmed = rawLine.trim();
    if (!trimmed || HORIZONTAL_RULE.test(trimmed) || isSpeechTableSeparator(trimmed)) {
      continue;
    }

    // Markdown table rows -> comma-separated cells
    if (trimmed.includes("|") && (trimmed.startsWith("|") || trimmed.endsWith("|"))) {
      const cells = trimmed
        .replace(/^\|/, "")
        .replace(/\|$/, "")
        .split("|")
        .map((cell) => cleanInlineMarkdown(cell))
        .filter((cell) => cell.length > 0);
      if (cells.length > 0) {
        segments.push(cells.join(", "));
      }
      continue;
    }

    // Strip leading blockquote, heading, task list, and bullet markers
    const stripped = trimmed
      .replace(/^(?:>\s*)+/, "")
      .replace(/^#{1,6}\s+/, "")
      .replace(/^(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?/, "");

    const cleaned = cleanInlineMarkdown(stripped);
    if (cleaned) {
      segments.push(cleaned);
    }
  }

  return segments.join(" ").replace(/\s+/g, " ").trim();
}

function sliceByCodePoints(text: string, rawMaxChars: number): readonly string[] {
  const maxChars = Math.max(1, Math.floor(rawMaxChars));
  const points = Array.from(text);
  const parts: string[] = [];
  let cursor = 0;

  while (cursor < points.length) {
    let end = Math.min(points.length, cursor + maxChars);
    if (end < points.length) {
      // Prefer breaking on whitespace or clause punctuation before hard split
      let breakAt = -1;
      for (let i = end; i > cursor + Math.floor(maxChars * 0.4); i -= 1) {
        const ch = points[i - 1] ?? "";
        if (ch === " " || ch === "," || ch === ";" || ch === ":" || ch === "、" || ch === "，") {
          breakAt = i;
          break;
        }
      }
      if (breakAt > cursor) end = breakAt;
    }
    const piece = points.slice(cursor, end).join("").trim();
    if (piece) parts.push(piece);
    cursor = end;
  }

  return parts;
}

/** Single-pass O(n) sentence splitter preserving mid-sentence dots (versions, filenames, decimals). */
function splitSentencesLinear(text: string): readonly string[] {
  const sentences: string[] = [];
  const len = text.length;
  let start = 0;
  let i = 0;

  while (i < len) {
    const ch = text[i] ?? "";
    if (CJK_TERMINATORS.has(ch)) {
      let end = i + 1;
      while (end < len && CJK_TERMINATORS.has(text[end] ?? "")) end += 1;
      const piece = text.slice(start, end).trim();
      if (piece) sentences.push(piece);
      start = end;
      i = end;
      continue;
    }
    if (ASCII_TERMINATORS.has(ch)) {
      let end = i + 1;
      while (end < len && ASCII_TERMINATORS.has(text[end] ?? "")) end += 1;
      const next = text[end];
      if (end === len || next === " " || next === "\t" || next === "\n") {
        const piece = text.slice(start, end).trim();
        if (piece) sentences.push(piece);
        start = end;
      }
      i = end;
      continue;
    }
    i += 1;
  }

  if (start < len) {
    const tail = text.slice(start).trim();
    if (tail) sentences.push(tail);
  }
  return sentences;
}

/**
 * Splits spoken text into Chromium-safe utterances (~15 s ceiling) on sentence/clause boundaries,
 * using a tighter character budget for CJK-heavy text and code-point-safe slicing for emoji.
 */
export function splitSpeechChunks(text: string, maxChars?: number): readonly string[] {
  const normalized = text.replace(/\s+/g, " ").trim();
  if (!normalized) return [];

  const cjkCount = (normalized.match(CJK_ANY_RE) ?? []).length;
  const isCjkHeavy = cjkCount > 0 && cjkCount / normalized.length >= 0.2;
  const limit = Math.max(1, Math.floor(maxChars ?? (isCjkHeavy ? 100 : 200)));

  if (normalized.length <= limit) return [normalized];

  const sentences = splitSentencesLinear(normalized);
  const chunks: string[] = [];
  let pending: string[] = [];
  let pendingLen = 0;

  const flush = () => {
    if (pending.length === 0) return;
    chunks.push(pending.join(" "));
    pending = [];
    pendingLen = 0;
  };

  for (const sentence of sentences) {
    if (sentence.length > limit) {
      flush();
      for (const sub of sliceByCodePoints(sentence, limit)) {
        chunks.push(sub);
      }
      continue;
    }
    const addedLen = pending.length === 0 ? sentence.length : sentence.length + 1;
    if (pendingLen + addedLen > limit) {
      flush();
    }
    pending.push(sentence);
    pendingLen += pending.length === 1 ? sentence.length : sentence.length + 1;
  }
  flush();

  return chunks;
}

/** Infers a BCP-47 speech locale from text script, falling back to the active UI locale. */
export function detectSpeechLocale(text: string, fallbackLocale: WebLocale): string {
  const hangul = (text.match(HANGUL_RE) ?? []).length;
  const kana = (text.match(KANA_RE) ?? []).length;
  const han = (text.match(HAN_RE) ?? []).length;
  const cyrillic = (text.match(CYRILLIC_RE) ?? []).length;

  if (hangul >= 2 && hangul >= kana) return "ko-KR";
  if (kana >= 2) return "ja-JP";
  if (han >= 2 && hangul === 0 && kana === 0) {
    return fallbackLocale === "ja" ? "ja-JP" : "zh-CN";
  }
  if (cyrillic >= 3) return "ru-RU";

  return LOCALE_TO_BCP47[fallbackLocale] ?? "en-US";
}

function normalizeTag(tag: string): string {
  return tag.trim().toLowerCase().replaceAll("_", "-");
}

function voiceScore(voice: SpeechSynthesisVoice, target: string, targetLang: string): number {
  const normalized = normalizeTag(voice.lang);
  if (!normalized) return 0;
  const exact = normalized === target;
  const prefix = !exact && normalized.split("-")[0] === targetLang;
  if (!exact && !prefix) return 0;

  let score = exact ? 100 : 50;
  if (voice.localService) score += 20;
  if (voice.default) score += 5;
  return score;
}

/** Selects the best local-first browser SpeechSynthesisVoice matching targetBcp47, or null. */
export function selectSpeechVoice(
  voices: readonly SpeechSynthesisVoice[],
  targetBcp47: string,
): SpeechSynthesisVoice | null {
  const target = normalizeTag(targetBcp47);
  const targetLang = target.split("-")[0] ?? target;
  let best: SpeechSynthesisVoice | null = null;
  let bestScore = 0;

  for (const voice of voices) {
    const score = voiceScore(voice, target, targetLang);
    if (score > bestScore) {
      bestScore = score;
      best = voice;
    }
  }
  return best;
}

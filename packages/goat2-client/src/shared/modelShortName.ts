import { NextCharIndex, type LinearScanMeter } from "./linearText.ts";

const FAMILY_PREFIXES = ["Claude ", "GPT-", "GPT ", "Gemini ", "Muse ", "Grok "] as const;

// Words that describe a variant within a family rather than name a model. Off the
// family's native provider there is no icon saying which family "4 Pro" belongs to.
const VARIANT_WORDS = new Set([
  "pro",
  "flash",
  "mini",
  "max",
  "lite",
  "nano",
  "ultra",
  "plus",
  "fast",
  "turbo",
  "preview",
  "latest",
  "thinking",
  "reasoning",
  "build",
  "code",
  "image",
  "vision",
  "audio",
  "live",
  "custom",
  "tools",
  "exp",
  "experimental",
  "chat",
  "tts",
  "stt",
  "non",
  "transcribe",
]);

const VERSION = /^v?\d+(?:\.\d+)*[a-z]?$/i;

const VENDOR_PREFIX = /^[A-Z][\w.&\- ]{0,24}: (?=\S)/;

export function modelShortName(
  name: string,
  nativeFamilies: ReadonlyArray<string>,
): string | undefined {
  const unprefixed = name.replace(VENDOR_PREFIX, "");
  const short =
    withoutFamily(unprefixed, nativeFamilies) ?? (namesModel(unprefixed) ? unprefixed : name);
  return short === name ? undefined : short;
}

function withoutFamily(name: string, nativeFamilies: ReadonlyArray<string>): string | undefined {
  const prefix = FAMILY_PREFIXES.find((candidate) => name.startsWith(candidate));
  if (!prefix) return undefined;
  const rest = name.slice(prefix.length).trim();
  const keep = nativeFamilies.includes(prefix)
    ? nonVersionWords(rest).length > 0
    : namesModel(rest);
  if (!keep) return undefined;
  return /\s/.test(rest) ? rest : rest.replaceAll("-", " ");
}

const DOT_LINE_TERMINATORS = "\n\r\u2028\u2029";

/**
 * text.replace(/\(.*?\)/g, " ") in linear time: each "(" closes at the next ")" unless a line terminator ("."
 * refuses those) comes first. The next ")" and the next line terminator come from tables built in one backward
 * pass, so no "(" rescans the text after it.
 */
export function replaceParentheticals(text: string, meter?: LinearScanMeter): string {
  const index = new NextCharIndex(text, meter);
  const nextBreak = new Int32Array(text.length + 1);
  nextBreak[text.length] = text.length;
  for (let i = text.length - 1; i >= 0; i -= 1) {
    if (meter) meter.steps += 1;
    nextBreak[i] = DOT_LINE_TERMINATORS.includes(text.charAt(i)) ? i : (nextBreak[i + 1] ?? text.length);
  }
  const parts: string[] = [];
  let cursor = 0;
  let open = index.next("(", 0);
  while (open !== -1) {
    const close = index.next(")", open + 1);
    // No ")" after this "(" means none after any later "(" either.
    if (close === -1) break;
    if ((nextBreak[open + 1] ?? text.length) > close) {
      parts.push(text.slice(cursor, open), " ");
      cursor = close + 1;
      open = index.next("(", cursor);
    } else {
      open = index.next("(", open + 1);
    }
  }
  return cursor === 0 ? text : parts.join("") + text.slice(cursor);
}

function nonVersionWords(text: string): ReadonlyArray<string> {
  return replaceParentheticals(text)
    .split(/[\s-]+/)
    .filter((word) => word.length > 0 && !VERSION.test(word));
}

function namesModel(text: string): boolean {
  return nonVersionWords(text).some((word) => !VARIANT_WORDS.has(word.toLowerCase()));
}

function nativeModelFamilies(driver: string | null | undefined): ReadonlyArray<string> {
  switch (driver) {
    case "codex":
      return ["GPT-", "GPT "];
    case "claudeAgent":
    case "claudeCloud":
      return ["Claude "];
    case "grok":
      return ["Grok "];
    case "antigravity":
      return ["Gemini "];
    case "muse":
      return ["Muse "];
    default:
      return [];
  }
}

export function resolveModelShortName(
  model: { readonly name: string; readonly shortName?: string | undefined },
  driver: string | null | undefined,
): string | undefined {
  return model.shortName || modelShortName(model.name, nativeModelFamilies(driver));
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Drops a leading sub-provider qualifier such as "anthropic/" that the row already implies. */
export function stripModelQualifier(value: string, qualifier: string | null | undefined): string {
  const trimmedQualifier = qualifier?.trim();
  if (!trimmedQualifier) {
    return value;
  }

  const pattern = new RegExp(`^${escapeRegExp(trimmedQualifier)}(?:\\s*[.:/-]\\s*|\\s+)`, "iu");
  return value.replace(pattern, "").trim() || value;
}

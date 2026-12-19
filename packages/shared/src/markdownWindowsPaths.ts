import type { Processor } from "unified";
import { decodeString } from "micromark-util-decode-string";
import { isJsWhitespace, trailingRunStart, type LinearScanMeter } from "@goat2/client/linear-text";
import { isWindowsAbsolutePath } from "./path.ts";

interface DestinationCompileContext {
  readonly stack: ReadonlyArray<{ readonly type: string; url?: string }>;
  resume(): string;
  sliceSerialize(token: unknown): string;
}

const ROOT_OR_SCHEME = /^(?:[\\/]|[a-z][a-z0-9+.-]*:)/i;

function keepWindowsPathDestination(this: DestinationCompileContext, token: unknown) {
  const decoded = this.resume();
  const authored = this.sliceSerialize(token);
  const node = this.stack.at(-1);
  if (!node) return;
  if (isWindowsAbsolutePath(authored)) {
    node.url = decodeString(authored.replaceAll("\\", "\\\\"));
    return;
  }
  node.url = decoded;
  if (node.type !== "image" && node.type !== "definition") return;
  const path = authored.split(/[?#]/, 1)[0] ?? "";
  if (!path.includes("\\")) return;
  const fileDrive = /^file:(?:\/{1,3}|\/\/localhost\/)[a-z]:[\\/]/i.test(path);
  // A lone punctuation escape in a filename (logo\_dark.png) is ordinary Markdown.
  const relative =
    !ROOT_OR_SCHEME.test(path) &&
    (path.lastIndexOf("/") > path.indexOf("\\") || /\\[\p{L}\p{N}]/u.test(path) || path.startsWith(".\\"));
  if (!fileDrive && !relative) return;
  // Check before URL parsing or workspace joining can collapse a parent segment.
  const normalized = decodeString(path.replaceAll("\\", "/"));
  if (relative && ROOT_OR_SCHEME.test(normalized)) return;
  node.url = /(?:^|\/)(?:\.|%2e){2}(?:\/|$)/i.test(normalized)
    ? ""
    : normalized + decodeString(authored.slice(path.length));
}

function isAsciiWord(char: string): boolean {
  const code = char.charCodeAt(0);
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122) ||
    code === 95
  );
}

function unfinishedDriveMatch(text: string, start: number): RegExpExecArray {
  const match: [string] = [text.slice(start)];
  return Object.assign(match, { index: start, input: text });
}

function unfinishedDrivePathExec(text: string, meter?: LinearScanMeter): RegExpExecArray | null {
  // `(?:^|\W)[A-Za-z]:(?:[\\/]\S*)?$` can only start beside the final non-whitespace word.
  // One backward whitespace search and one forward word scan avoid retrying the suffix per drive letter.
  const wordStart = trailingRunStart(text, (char) => !isJsWhitespace(char), meter);
  for (let index = Math.max(0, wordStart - 2); index <= text.length - 2; index += 1) {
    if (meter) meter.steps += 1;
    const letter = text.charCodeAt(index);
    if (
      !((letter >= 65 && letter <= 90) || (letter >= 97 && letter <= 122)) ||
      text.charAt(index + 1) !== ":"
    ) {
      continue;
    }
    const start = index === 0 ? 0 : isAsciiWord(text.charAt(index - 1)) ? -1 : index - 1;
    if (start < 0) continue;
    if (index + 2 === text.length) {
      return unfinishedDriveMatch(text, start);
    }
    const separator = text.charAt(index + 2);
    if (separator === "/" || separator === "\\") {
      return unfinishedDriveMatch(text, start);
    }
  }
  return null;
}

// A drive path that has not reached whitespace yet: `C:`, `C:\Users\me`, `C:/work`.
// The exec/test surface keeps clipboard callers unchanged while replacing the original regex.
export const UNFINISHED_DRIVE_PATH = {
  exec: unfinishedDrivePathExec,
  test(text: string, meter?: LinearScanMeter): boolean {
    return unfinishedDrivePathExec(text, meter) !== null;
  },
};

interface EscapeCompileContext {
  readonly stack: ReadonlyArray<{
    readonly type: string;
    children?: Array<{ type: string; value?: string }>;
  }>;
}

const WHITESPACE = /\s/g;
// Text nodes only grow by appending while parsing, so each one is scanned for whitespace once.
const wordScans = new WeakMap<object, { scannedTo: number; wordStart: number }>();

function keepWindowsPathEscape(this: EscapeCompileContext) {
  const text = this.stack.at(-1)?.children?.at(-1);
  if (text?.type !== "text" || text.value === undefined) return;
  let scan = wordScans.get(text);
  // A node another extension shortened since the last escape is rescanned from its start.
  if (!scan || scan.scannedTo > text.value.length) {
    wordScans.set(text, (scan = { scannedTo: 0, wordStart: 0 }));
  }
  WHITESPACE.lastIndex = scan.scannedTo;
  while (WHITESPACE.exec(text.value)) scan.wordStart = WHITESPACE.lastIndex;
  // A prose path cannot cross whitespace, so preceding words cannot affect this escape.
  const end = text.value.length - 1;
  if (UNFINISHED_DRIVE_PATH.test(text.value.slice(scan.wordStart, end))) {
    text.value = `${text.value.slice(0, end)}\\${text.value.slice(end)}`;
  }
  scan.scannedTo = text.value.length;
}

function keepWindowsProsePathEscape(this: EscapeCompileContext) {
  // Destinations, titles, and labels are buffered in a fragment.
  if (this.stack.at(-1)?.type !== "fragment") keepWindowsPathEscape.call(this);
}

/**
 * Keeps escapes inside drive paths in prose only, for parsers that already escape Windows
 * destinations themselves. Prose paths end at whitespace: past that, nothing tells a path
 * from a sentence, and `C:\x and \*this\*` must still read `*this*`.
 */
export function remarkKeepWindowsProsePaths(this: Processor) {
  (this.data().fromMarkdownExtensions ??= []).push({
    exit: { characterEscape: keepWindowsProsePathEscape },
  });
}

/**
 * CommonMark reads the `\.` in `C:\me\.t3\shot.png` as an escape. Every backslash in a
 * Windows path is a separator, so link, image, and definition destinations that are
 * Windows paths keep the text as written, and so do escapes inside drive paths.
 */
export function remarkKeepWindowsPaths(this: Processor) {
  (this.data().fromMarkdownExtensions ??= []).push({
    exit: {
      resourceDestinationString: keepWindowsPathDestination,
      definitionDestinationString: keepWindowsPathDestination,
      characterEscape: keepWindowsPathEscape,
    },
  });
}

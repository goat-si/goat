// Native mobile (iOS SwiftUI + Android Jetpack Compose) architecture quality ratchets:
//   - ios-swift-file-lines-over-800: non-glyph Swift files >= 800 lines under apps/mobile-ios/Sources/
//   - android-kotlin-file-lines-over-800: non-glyph Kotlin files >= 800 lines under apps/mobile-android/app/src/main/java/si/goat/mobile/
//   - android-prod-java-util-base64: java.util.Base64 references in apps/mobile-android/app/src/main/ (API 24-25 crash guard)
//   - android-prod-reflection: java.lang.reflect / Class.forName usage in apps/mobile-android/app/src/main/java/si/goat/mobile/ (R8 shrink-only guard)
//   - android-lazy-unprefixed-dynamic-key: lazy list keys that start with a host value beside fixed keys (duplicate keys crash Compose)
//
// Zero third-party runtime imports so scripts/check-native-mobile-ratchets.ts can run in native-ios.yml / native-android.yml
// without pnpm install or node_modules.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import type { RatchetFinding } from "./ratchets.ts";

export const NATIVE_MOBILE_RATCHET_IDS = [
  "ios-swift-file-lines-over-800",
  "android-kotlin-file-lines-over-800",
  "android-prod-java-util-base64",
  "android-prod-reflection",
  "android-lazy-unprefixed-dynamic-key",
] as const;

export type NativeMobileRatchetId = (typeof NATIVE_MOBILE_RATCHET_IDS)[number];

export const NATIVE_MOBILE_MAX_FILE_LINES = 800;

export const NATIVE_MOBILE_DESCRIPTIONS: Readonly<Record<NativeMobileRatchetId, string>> = {
  "ios-swift-file-lines-over-800":
    "Non-glyph Swift files in apps/mobile-ios/Sources/ with >= 800 lines (GoatProviderGlyph.swift and GoatFileEntryGlyph.swift excluded; scripts/lib/ratchet-native-mobile.ts)",
  "android-kotlin-file-lines-over-800":
    "Non-glyph Kotlin files in apps/mobile-android/app/src/main/java/si/goat/mobile/ with >= 800 lines (GoatProviderGlyph.kt excluded; scripts/lib/ratchet-native-mobile.ts)",
  "android-prod-java-util-base64":
    "java.util.Base64 occurrences in apps/mobile-android/app/src/main/ Kotlin/Java code (comments and strings excluded; prevents API 24-25 NoClassDefFoundError without desugaring; scripts/lib/ratchet-native-mobile.ts)",
  "android-prod-reflection":
    "java.lang.reflect and Class.forName occurrences in apps/mobile-android/app/src/main/java/si/goat/mobile/ Kotlin/Java code (comments and strings excluded; shrink-only R8 safety ceiling; scripts/lib/ratchet-native-mobile.ts)",
  "android-lazy-unprefixed-dynamic-key":
    "Keyed item/items/itemsIndexed/stickyHeader calls in apps/mobile-android/app/src/main/java/si/goat/mobile/ whose key does not start with fixed text, in a lazy list that also has a fixed key or in a LazyListScope extension (Compose ends the app when two keys meet; keys prepared elsewhere are not seen; scripts/lib/ratchet-native-mobile.ts)",
};

export const IOS_GLYPH_EXCLUDED_FILES: ReadonlySet<string> = new Set([
  "apps/mobile-ios/Sources/DesignSystem/GoatProviderGlyph.swift",
  "apps/mobile-ios/Sources/DesignSystem/GoatFileEntryGlyph.swift",
]);

export const ANDROID_GLYPH_EXCLUDED_FILES: ReadonlySet<string> = new Set([
  "apps/mobile-android/app/src/main/java/si/goat/mobile/designsystem/components/GoatProviderGlyph.kt",
]);

const IOS_SOURCES_SWIFT = /^apps\/mobile-ios\/Sources\/.+\.swift$/u;
const ANDROID_MOBILE_KOTLIN = /^apps\/mobile-android\/app\/src\/main\/java\/si\/goat\/mobile\/.+\.kt$/u;
const ANDROID_MAIN_JVM = /^apps\/mobile-android\/app\/src\/main\/.+\.(?:kt|java)$/u;
const ANDROID_MOBILE_JVM = /^apps\/mobile-android\/app\/src\/main\/java\/si\/goat\/mobile\/.+\.(?:kt|java)$/u;

// Matches explicit java.util.Base64 references (optionally chained to get*Encoder/Decoder so a single call counts once)
// as well as bare Base64.get*Encoder/Decoder calls brought into scope via wildcard `import java.util.*`
// (android.util.Base64 has no get*Encoder/get*Decoder methods).
const JAVA_UTIL_BASE64_RE =
  /\bjava\s*\.\s*util\s*\.\s*Base64(?:\s*\.\s*get(?:Url|Mime)?(?:Encoder|Decoder))?\b|\bBase64\s*\.\s*get(?:Url|Mime)?(?:Encoder|Decoder)\b/gu;
const ANDROID_REFLECTION_RE = /\bjava\s*\.\s*lang\s*\.\s*reflect\b|\bClass\s*(?:\.|::)\s*forName\b/gu;

function normalizePath(filePath: string): string {
  return filePath.replaceAll("\\", "/").replace(/^\.\//u, "");
}

function countFileLines(text: string): number {
  let lines = 0;
  for (let index = text.indexOf("\n"); index !== -1; index = text.indexOf("\n", index + 1)) {
    lines++;
  }
  return text.length > 0 && !text.endsWith("\n") ? lines + 1 : lines;
}

/**
 * Mask Kotlin line comments, nested block comments, char literals, and string/raw-string literals while keeping
 * `${ ... }` template expression bodies unmasked (and recursively masking comments/strings inside them).
 * Every newline is preserved so line numbers remain exact.
 */
export function maskKotlinCode(text: string): string {
  const out = text.split("");
  const len = text.length;
  const blank = (start: number, end: number): void => {
    for (let k = start; k < end && k < len; k++) {
      if (text[k] !== "\n") out[k] = " ";
    }
  };

  let i = 0;

  const scanCharLiteral = (): void => {
    const start = i;
    i++;
    while (i < len) {
      if (text[i] === "\\") {
        i += 2;
        continue;
      }
      if (text[i] === "'" || text[i] === "\n") {
        i++;
        break;
      }
      i++;
    }
    blank(start, i);
  };

  const scanRawString = (): void => {
    blank(i, i + 3);
    i += 3;
    while (i < len) {
      if (text.startsWith('"""', i)) {
        const closeStart = i;
        i += 3;
        // Kotlin allows trailing extra quotes inside """..."""" — consume all contiguous closing quotes.
        while (i < len && text[i] === '"') i++;
        blank(closeStart, i);
        return;
      }
      if (text[i] === "$" && text[i + 1] === "{") {
        blank(i, i + 2);
        i += 2;
        scanCode(true);
        continue;
      }
      if (text[i] !== "\n") out[i] = " ";
      i++;
    }
  };

  const scanDoubleQuotedString = (): void => {
    out[i] = " ";
    i++;
    while (i < len) {
      const ch = text[i];
      if (ch === "\\") {
        blank(i, i + 2);
        i += 2;
        continue;
      }
      if (ch === "$" && text[i + 1] === "{") {
        blank(i, i + 2);
        i += 2;
        scanCode(true);
        continue;
      }
      if (ch === '"') {
        out[i] = " ";
        i++;
        return;
      }
      if (ch === "\n") {
        i++;
        return;
      }
      out[i] = " ";
      i++;
    }
  };

  const scanCode = (stopAtCloseBrace: boolean): void => {
    let braceDepth = 0;
    while (i < len) {
      if (text[i] === "/" && text[i + 1] === "/") {
        const start = i;
        const nl = text.indexOf("\n", i);
        i = nl < 0 ? len : nl;
        blank(start, i);
        continue;
      }
      if (text[i] === "/" && text[i + 1] === "*") {
        const start = i;
        let depth = 1;
        i += 2;
        while (i < len && depth > 0) {
          if (text[i] === "/" && text[i + 1] === "*") {
            depth++;
            i += 2;
          } else if (text[i] === "*" && text[i + 1] === "/") {
            depth--;
            i += 2;
          } else {
            i++;
          }
        }
        blank(start, i);
        continue;
      }
      if (text.startsWith('"""', i)) {
        scanRawString();
        continue;
      }
      if (text[i] === '"') {
        scanDoubleQuotedString();
        continue;
      }
      if (text[i] === "'") {
        scanCharLiteral();
        continue;
      }
      if (stopAtCloseBrace) {
        if (text[i] === "{") {
          braceDepth++;
        } else if (text[i] === "}") {
          if (braceDepth === 0) {
            out[i] = " ";
            i++;
            return;
          }
          braceDepth--;
        }
      }
      i++;
    }
  };

  scanCode(false);
  return out.join("");
}

/**
 * Mask Java line comments, non-nested block comments, Java 15+ text blocks (honoring backslash escapes such as `\"""`),
 * double-quoted strings, and char literals while preserving every newline.
 */
export function maskJavaCode(text: string): string {
  const out = text.split("");
  const len = text.length;
  const blank = (start: number, end: number): void => {
    for (let k = start; k < end && k < len; k++) {
      if (text[k] !== "\n") out[k] = " ";
    }
  };

  let i = 0;
  while (i < len) {
    const start = i;
    if (text[i] === "/" && text[i + 1] === "/") {
      const nl = text.indexOf("\n", i);
      i = nl < 0 ? len : nl;
      blank(start, i);
      continue;
    }
    if (text[i] === "/" && text[i + 1] === "*") {
      const close = text.indexOf("*/", i + 2);
      i = close < 0 ? len : close + 2;
      blank(start, i);
      continue;
    }
    if (text.startsWith('"""', i)) {
      i += 3;
      while (i < len) {
        if (text[i] === "\\") {
          i += 2;
          continue;
        }
        if (text.startsWith('"""', i)) {
          i += 3;
          break;
        }
        i++;
      }
      blank(start, i);
      continue;
    }
    if (text[i] === '"') {
      i++;
      while (i < len) {
        if (text[i] === "\\") {
          i += 2;
          continue;
        }
        if (text[i] === '"' || text[i] === "\n") {
          i++;
          break;
        }
        i++;
      }
      blank(start, i);
      continue;
    }
    if (text[i] === "'") {
      i++;
      while (i < len) {
        if (text[i] === "\\") {
          i += 2;
          continue;
        }
        if (text[i] === "'" || text[i] === "\n") {
          i++;
          break;
        }
        i++;
      }
      blank(start, i);
      continue;
    }
    i++;
  }
  return out.join("");
}

function pushPatternFindings(
  findings: RatchetFinding[],
  ratchet: NativeMobileRatchetId,
  file: string,
  masked: string,
  pattern: RegExp,
): void {
  pattern.lastIndex = 0;
  let line = 1;
  let cursor = 0;
  for (const match of masked.matchAll(pattern)) {
    const idx = match.index ?? 0;
    for (let i = cursor; i < idx; i++) {
      if (masked[i] === "\n") line++;
    }
    cursor = idx;
    const detail = match[0].replace(/\s+/gu, " ").trim();
    findings.push({ ratchet, file, line, detail });
  }
}

const LAZY_CONTAINER_RE =
  /\bLazy(?:Column|Row|(?:Vertical|Horizontal)(?:Staggered)?Grid)\b|\bLazy(?:List|Grid|StaggeredGrid)Scope\s*\.\s*\w+/gu;
const LAZY_ITEM_CALL_RE = /(?<![.\w])(?:item|items|itemsIndexed|stickyHeader)\s*\(/gu;
const FIXED_KEY_RE = /^(?:"[^"$]*"|[A-Z][A-Z0-9_]*)$/u;
const PREFIXED_KEY_RE = /^"[^"$]/u;
// The value was made as a key elsewhere: row.key, row.stableKey, keys[index], keyOf(row), or the first of a (key, row) pair.
const PREPARED_KEY_RE = /(?:^|\.)(?:key|first|\w+Key)$|^\w*[kK]eys\[\w+\]$|Key\([^()]*\)$/u;

/** The index of the bracket that closes the one at `open` in masked code. */
function closingBracket(masked: string, open: number): number {
  let depth = 0;
  for (let index = open; index < masked.length; index++) {
    if ("({[".includes(masked[index] ?? "")) depth++;
    else if (")}]".includes(masked[index] ?? "") && --depth === 0) return index;
  }
  return masked.length;
}

/** The top-level arguments of the call whose bracket opens at `open`: where each starts and ends. */
function callArguments(masked: string, open: number): [number, number][] {
  const close = closingBracket(masked, open);
  const parts: [number, number][] = [];
  let start = open + 1;
  for (let index = start; index < close; index++) {
    if ("({[".includes(masked[index] ?? "")) index = closingBracket(masked, index);
    else if (masked[index] === ",") {
      parts.push([start, index]);
      start = index + 1;
    }
  }
  return [...parts, [start, close]];
}

/** The key of a lazy list call, named or in its place (first for an item, second for items), without the lambda around it. */
function lazyKeyExpression(text: string, masked: string, open: number, callee: string): string | null {
  const parts = callArguments(masked, open);
  const named = parts.find(([start, end]) => /^\s*key\s*=(?!=)/u.test(masked.slice(start, end)));
  const part = named ?? parts[callee.startsWith("items") ? 1 : 0];
  if (!part || (!named && /^\s*\w+\s*=(?!=)/u.test(masked.slice(part[0], part[1])))) return null;
  const start = named ? masked.indexOf("=", part[0]) + 1 : part[0];
  const key = text.slice(start, part[1]).replace(/^(?:\s|\/\/[^\n]*\n|\/\*[\s\S]*?\*\/)+/u, "").trim();
  if (key === "" || key === "null") return null;
  return key.startsWith("{") ? key.slice(1, -1).replace(/^\s*[\w\s,():]+->/u, "").trim() : key;
}

/** Where the rows of a lazy list, or of an extension that adds rows, stand. */
function lazyRowsRange(masked: string, afterName: number, isExtension: boolean): [number, number] | null {
  const skipSpace = (from: number): number => from + (/^\s*/u.exec(masked.slice(from, from + 400))?.[0].length ?? 0);
  let open = skipSpace(afterName);
  if (masked[open] === "(") open = skipSpace(closingBracket(masked, open) + 1);
  if (isExtension) open = skipSpace(open + (/^:\s*[\w.]+/u.exec(masked.slice(open, open + 80))?.[0].length ?? 0));
  if (masked[open] === "{") return [open, closingBracket(masked, open)];
  if (!isExtension || masked[open] !== "=") return null;
  let end = skipSpace(open + 1);
  while (end < masked.length && masked[end] !== "\n") end = "({[".includes(masked[end] ?? "") ? closingBracket(masked, end) + 1 : end + 1;
  return [open, end];
}

/** Keys that start with a value of the host although fixed keys stand in the same lazy list. */
function pushUnprefixedLazyKeyFindings(findings: RatchetFinding[], file: string, text: string, masked: string): void {
  const reported = new Set<number>();
  for (const container of masked.matchAll(LAZY_CONTAINER_RE)) {
    const isExtension = container[0].includes("Scope");
    const rows = lazyRowsRange(masked, container.index + container[0].length, isExtension);
    if (!rows) continue;
    const keys = [...masked.slice(rows[0], rows[1]).matchAll(LAZY_ITEM_CALL_RE)].flatMap(call => {
      const at = rows[0] + call.index;
      const key = lazyKeyExpression(text, masked, at + call[0].length - 1, call[0]);
      return key === null ? [] : [{ at, key }];
    });
    // An extension adds rows to a list it does not see, so its keys always need the prefix.
    if (!isExtension && !keys.some(({ key }) => FIXED_KEY_RE.test(key))) continue;
    for (const { at, key } of keys) {
      if (FIXED_KEY_RE.test(key) || PREFIXED_KEY_RE.test(key) || PREPARED_KEY_RE.test(key) || reported.has(at)) continue;
      reported.add(at);
      findings.push({
        ratchet: "android-lazy-unprefixed-dynamic-key",
        file,
        line: masked.slice(0, at).split("\n").length,
        detail: key.replace(/\s+/gu, " "),
      });
    }
  }
}

export function isNativeMobileScannedFile(filePath: string): boolean {
  const file = normalizePath(filePath);
  return IOS_SOURCES_SWIFT.test(file) || ANDROID_MAIN_JVM.test(file);
}

/** Analyze a single iOS Swift or Android Kotlin/Java source file against the native mobile ratchets. */
export function analyzeNativeMobileSource(filePath: string, text: string): RatchetFinding[] {
  const file = normalizePath(filePath);
  const findings: RatchetFinding[] = [];

  if (IOS_SOURCES_SWIFT.test(file)) {
    if (!IOS_GLYPH_EXCLUDED_FILES.has(file)) {
      const lines = countFileLines(text);
      if (lines >= NATIVE_MOBILE_MAX_FILE_LINES) {
        findings.push({
          ratchet: "ios-swift-file-lines-over-800",
          file,
          line: lines,
          detail: `${lines} lines (>= ${NATIVE_MOBILE_MAX_FILE_LINES})`,
        });
      }
    }
    return findings;
  }

  if (ANDROID_MOBILE_KOTLIN.test(file) && !ANDROID_GLYPH_EXCLUDED_FILES.has(file)) {
    const lines = countFileLines(text);
    if (lines >= NATIVE_MOBILE_MAX_FILE_LINES) {
      findings.push({
        ratchet: "android-kotlin-file-lines-over-800",
        file,
        line: lines,
        detail: `${lines} lines (>= ${NATIVE_MOBILE_MAX_FILE_LINES})`,
      });
    }
  }

  const checkBase64 = ANDROID_MAIN_JVM.test(file);
  const checkReflection = ANDROID_MOBILE_JVM.test(file);
  if (checkBase64 || checkReflection) {
    const masked = file.endsWith(".java") ? maskJavaCode(text) : maskKotlinCode(text);
    if (checkBase64) {
      pushPatternFindings(findings, "android-prod-java-util-base64", file, masked, JAVA_UTIL_BASE64_RE);
    }
    if (checkReflection) {
      pushPatternFindings(findings, "android-prod-reflection", file, masked, ANDROID_REFLECTION_RE);
    }
    if (ANDROID_MOBILE_KOTLIN.test(file)) pushUnprefixedLazyKeyFindings(findings, file, text, masked);
  }

  return findings;
}

export function listNativeMobileFiles(repoRoot: string): string[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    [
      "ls-files",
      "-z",
      "--cached",
      "--others",
      "--exclude-standard",
      "--",
      "apps/mobile-ios/Sources",
      "apps/mobile-android/app/src/main",
    ],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const unique = new Set<string>();
  for (const entry of raw.split("\0")) {
    if (!entry || !isNativeMobileScannedFile(entry)) continue;
    try {
      if (NodeFS.statSync(NodePath.join(repoRoot, entry)).isFile()) unique.add(entry);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
  }
  return [...unique].sort();
}

export function measureNativeMobileRatchets(
  repoRoot: string,
  files: readonly string[] = listNativeMobileFiles(repoRoot),
): Record<NativeMobileRatchetId, RatchetFinding[]> {
  const byRatchet: Record<NativeMobileRatchetId, RatchetFinding[]> = {
    "ios-swift-file-lines-over-800": [],
    "android-kotlin-file-lines-over-800": [],
    "android-prod-java-util-base64": [],
    "android-prod-reflection": [],
    "android-lazy-unprefixed-dynamic-key": [],
  };
  for (const file of files) {
    const text = NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    for (const finding of analyzeNativeMobileSource(file, text)) {
      byRatchet[finding.ratchet as NativeMobileRatchetId].push(finding);
    }
  }
  return byRatchet;
}

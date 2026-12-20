// Native mobile (iOS SwiftUI + Android Jetpack Compose) architecture quality ratchets:
//   - ios-swift-file-lines-over-800: non-glyph Swift files >= 800 lines under apps/mobile-ios/Sources/
//   - android-kotlin-file-lines-over-800: non-glyph Kotlin files >= 800 lines under apps/mobile-android/app/src/main/java/si/goat/mobile/
//   - android-prod-java-util-base64: java.util.Base64 references in apps/mobile-android/app/src/main/ (API 24-25 crash guard)
//   - android-prod-reflection: java.lang.reflect / Class.forName usage in apps/mobile-android/app/src/main/java/si/goat/mobile/ (R8 shrink-only guard)
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { maskKotlin } from "./ratchet-android-expoview.ts";
import { countLines, normalizeRepoPath } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const NATIVE_MOBILE_RATCHET_IDS = [
  "ios-swift-file-lines-over-800",
  "android-kotlin-file-lines-over-800",
  "android-prod-java-util-base64",
  "android-prod-reflection",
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

const JAVA_UTIL_BASE64_RE = /\bjava\s*\.\s*util\s*\.\s*Base64\b/gu;
const ANDROID_REFLECTION_RE = /\bjava\s*\.\s*lang\s*\.\s*reflect\b|\bClass\s*(?:\.|::)\s*forName\b/gu;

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

export function isNativeMobileScannedFile(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  return IOS_SOURCES_SWIFT.test(file) || ANDROID_MAIN_JVM.test(file);
}

/** Analyze a single iOS Swift or Android Kotlin/Java source file against all four native mobile ratchets. */
export function analyzeNativeMobileSource(filePath: string, text: string): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  const findings: RatchetFinding[] = [];

  if (IOS_SOURCES_SWIFT.test(file)) {
    if (!IOS_GLYPH_EXCLUDED_FILES.has(file)) {
      const lines = countLines(text);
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
    const lines = countLines(text);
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
    const masked = maskKotlin(text);
    if (checkBase64) {
      pushPatternFindings(findings, "android-prod-java-util-base64", file, masked, JAVA_UTIL_BASE64_RE);
    }
    if (checkReflection) {
      pushPatternFindings(findings, "android-prod-reflection", file, masked, ANDROID_REFLECTION_RE);
    }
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
  };
  for (const file of files) {
    const text = NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    for (const finding of analyzeNativeMobileSource(file, text)) {
      byRatchet[finding.ratchet as NativeMobileRatchetId].push(finding);
    }
  }
  return byRatchet;
}

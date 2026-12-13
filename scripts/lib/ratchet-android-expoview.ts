// Android ExpoView layout integrity gate: ExpoView suppresses React Native's Yoga/Android requestLayout()
// propagation unless `override val shouldUseAndroidLayout = true` (or manual `onMeasure` + `onLayout`) is provided.
// An ExpoView subclass embedding RecyclerView, WebView, ViewPager2, or NestedScrollView without that opt-in freezes
// child measurement/layout on Android.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { normalizeRepoPath } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const ANDROID_EXPOVIEW_RATCHET_ID = "android-expoview-missing-layout" as const;

export const ANDROID_EXPOVIEW_DESCRIPTION =
  "Android ExpoView subclasses embedding RecyclerView/WebView/ViewPager2/NestedScrollView without override val shouldUseAndroidLayout = true (or manual onMeasure+onLayout) beyond scripts/android-expoview-layout-allowlist.json (custom subclasses of those views are outside the identifier scan; scripts/lib/ratchet-android-expoview.ts)";

export const ANDROID_EXPOVIEW_ALLOWLIST_FILE = "scripts/android-expoview-layout-allowlist.json";

export interface AndroidExpoViewAllowlistEntry {
  readonly file: string;
  readonly className: string;
  readonly reason: string;
}

export interface AndroidExpoViewAllowlist {
  readonly entries: readonly AndroidExpoViewAllowlistEntry[];
}

export const ANDROID_EXPOVIEW_ALLOWLIST: readonly AndroidExpoViewAllowlistEntry[] = (
  JSON.parse(
    NodeFS.readFileSync(
      NodePath.join(NodePath.dirname(fileURLToPath(import.meta.url)), "../..", ANDROID_EXPOVIEW_ALLOWLIST_FILE),
      "utf8",
    ),
  ) as AndroidExpoViewAllowlist
).entries;

const ANDROID_MODULE_KOTLIN = /^apps\/mobile\/modules\/[^/]+\/android\/src\/main\/.+\.kt$/u;
const LAYOUT_DEPENDENT_VIEW = /\b(?:RecyclerView|WebView|ViewPager2|NestedScrollView)\b/u;
const SHOULD_USE_ANDROID_LAYOUT_TRUE =
  /\boverride\s+val\s+shouldUseAndroidLayout(?:\s*:\s*(?:kotlin\.)?Boolean)?\s*(?:=\s*true\b|get\s*\(\s*\)\s*(?:=\s*true\b|\{\s*return\s+true\s*;?\s*\}))/u;
const OVERRIDE_ON_MEASURE = /\boverride\s+fun\s+onMeasure\s*\(/u;
const OVERRIDE_ON_LAYOUT = /\boverride\s+fun\s+onLayout\s*\(/u;

export function isAndroidModuleKotlinSource(filePath: string): boolean {
  return ANDROID_MODULE_KOTLIN.test(normalizeRepoPath(filePath));
}

/**
 * Blank Kotlin line comments, nested block comments, raw triple-quoted strings ("""..."""), regular double-quoted
 * strings, and char literals ('{', '\'') while keeping every newline so line numbers and brace balancing stay exact.
 */
export function maskKotlin(text: string): string {
  const out = text.split("");
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) if (text[k] !== "\n") out[k] = " ";
  };
  for (let i = 0; i < text.length;) {
    const start = i;
    if (text[i] === "/" && text[i + 1] === "/") {
      const end = text.indexOf("\n", i);
      const stop = end < 0 ? text.length : end;
      blank(start, stop);
      i = stop;
      continue;
    }
    if (text[i] === "/" && text[i + 1] === "*") {
      let depth = 1;
      i += 2;
      while (i < text.length && depth > 0) {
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
      i += 3;
      const close = text.indexOf('"""', i);
      if (close < 0) {
        blank(start, text.length);
        break;
      }
      // Kotlin allows trailing extra quotes inside """..."""" — consume all contiguous closing quotes.
      i = close + 3;
      while (text[i] === '"') i++;
      blank(start, i);
      continue;
    }
    if (text[i] === '"') {
      i++;
      while (i < text.length) {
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
      while (i < text.length) {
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

export interface ExpoViewClassInfo {
  readonly name: string;
  readonly line: number;
  readonly body: string;
}

/** Extract every class declaration whose supertype list inherits from ExpoView, with its balanced `{ ... }` body. */
export function findExpoViewClasses(maskedKotlin: string): ExpoViewClassInfo[] {
  const classes: ExpoViewClassInfo[] = [];
  for (const m of maskedKotlin.matchAll(/\bclass\s+([A-Za-z_][A-Za-z0-9_]*)\b/gu)) {
    const classStart = m.index ?? 0;
    const className = m[1] ?? "";
    // Skip `::class` references where `class` is preceded by `::`.
    if (classStart >= 2 && maskedKotlin.slice(classStart - 2, classStart) === "::") continue;
    let i = classStart + m[0].length;
    let paren = 0;
    let angle = 0;
    let colonAt = -1;
    let openBrace = -1;
    while (i < maskedKotlin.length) {
      const ch = maskedKotlin[i];
      if (ch === "(") paren++;
      else if (ch === ")" && paren > 0) paren--;
      else if (ch === "<") angle++;
      else if (ch === ">" && angle > 0) angle--;
      else if (paren === 0 && angle === 0) {
        if (ch === ":" && colonAt < 0 && maskedKotlin[i + 1] !== ":") {
          colonAt = i;
        } else if (ch === "{") {
          openBrace = i;
          break;
        } else if (ch === ";") {
          break;
        } else if (
          /[a-z]/u.test(ch ?? "") &&
          (i === 0 || !/[A-Za-z0-9_]/u.test(maskedKotlin[i - 1] ?? "")) &&
          /^(?:class|interface|object|fun|val|var|typealias|package|import)\b/u.test(maskedKotlin.slice(i))
        ) {
          // Bodyless class declaration (e.g. `data class Foo(val x: Int)`) ended before the next declaration.
          break;
        }
      }
      i++;
    }
    if (colonAt < 0 || openBrace < 0) continue;
    const supertypes = maskedKotlin.slice(colonAt + 1, openBrace);
    if (!/\bExpoView\b/u.test(supertypes)) continue;

    // Balance `{ ... }` for the class body.
    let depth = 1;
    let end = openBrace + 1;
    while (end < maskedKotlin.length && depth > 0) {
      if (maskedKotlin[end] === "{") depth++;
      else if (maskedKotlin[end] === "}") depth--;
      end++;
    }
    if (depth !== 0) continue;
    const line = (maskedKotlin.slice(0, classStart).match(/\n/gu)?.length ?? 0) + 1;
    classes.push({
      name: className,
      line,
      body: maskedKotlin.slice(openBrace + 1, end - 1),
    });
  }
  return classes;
}

/**
 * Blank out `{ ... }` bodies of nested classes, objects, and functions inside a class body (depth >= 1 relative to
 * the class body itself), keeping top-level member headers and simple `get() { return true }` bodies so nested types
 * cannot spoof top-level `shouldUseAndroidLayout`, `onMeasure`, or `onLayout` overrides.
 */
function topLevelMemberSurface(classBody: string): string {
  const out = classBody.split("");
  let depth = 0;
  let inAllowedGetter = false;
  for (let i = 0; i < classBody.length; i++) {
    const ch = classBody[i];
    if (ch === "{") {
      depth++;
      // Keep simple getter blocks for shouldUseAndroidLayout (`get() { return true }`) intact while blanking deeper blocks.
      if (depth === 1) {
        const prefix = classBody.slice(Math.max(0, i - 96), i);
        if (/\bshouldUseAndroidLayout(?:\s*:\s*(?:kotlin\.)?Boolean)?\s*get\s*\(\s*\)\s*$/u.test(prefix)) {
          inAllowedGetter = true;
          continue;
        }
      }
      out[i] = " ";
    } else if (ch === "}") {
      const keepClose = depth === 1 && inAllowedGetter;
      if (depth === 1) inAllowedGetter = false;
      if (depth > 0) depth--;
      if (!keepClose) out[i] = " ";
    } else if (depth > 0) {
      if (!(depth === 1 && inAllowedGetter) && ch !== "\n") out[i] = " ";
    }
  }
  return out.join("");
}

export interface ExpoViewViolation {
  readonly file: string;
  readonly line: number;
  readonly className: string;
  readonly embeddedView: string;
}

/** Analyze one Kotlin source file for ExpoView subclasses missing Android layout opt-in. */
export function findAndroidExpoViewViolations(filePath: string, text: string): ExpoViewViolation[] {
  const file = normalizeRepoPath(filePath);
  if (!isAndroidModuleKotlinSource(file)) return [];
  const masked = maskKotlin(text);
  const violations: ExpoViewViolation[] = [];
  for (const cls of findExpoViewClasses(masked)) {
    const embedded = LAYOUT_DEPENDENT_VIEW.exec(cls.body);
    if (!embedded) continue;
    const surface = topLevelMemberSurface(cls.body);
    const hasShouldUse = SHOULD_USE_ANDROID_LAYOUT_TRUE.test(surface);
    const hasManualMeasureAndLayout = OVERRIDE_ON_MEASURE.test(surface) && OVERRIDE_ON_LAYOUT.test(surface);
    if (hasShouldUse || hasManualMeasureAndLayout) continue;
    violations.push({
      file,
      line: cls.line,
      className: cls.name,
      embeddedView: embedded[0],
    });
  }
  return violations;
}

/** Compare violations against the shrink-only allowlist: report any unlisted violation and any stale allowlist entry. */
export function evaluateAndroidExpoViewFindings(
  violations: readonly ExpoViewViolation[],
  allowlist: readonly AndroidExpoViewAllowlistEntry[],
  exists: (file: string) => boolean,
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  const allowedKeys = new Set(allowlist.map((e) => `${normalizeRepoPath(e.file)}#${e.className}`));
  const foundKeys = new Set<string>();
  for (const v of violations) {
    const key = `${v.file}#${v.className}`;
    foundKeys.add(key);
    if (allowedKeys.has(key)) continue;
    findings.push({
      ratchet: ANDROID_EXPOVIEW_RATCHET_ID,
      file: v.file,
      line: v.line,
      detail: `${v.className} extends ExpoView and embeds ${v.embeddedView} without \`override val shouldUseAndroidLayout = true\` (or manual onMeasure + onLayout)`,
    });
  }
  for (const entry of allowlist) {
    const file = normalizeRepoPath(entry.file);
    const key = `${file}#${entry.className}`;
    if (foundKeys.has(key)) continue;
    const status = exists(file) ? "is now compliant" : "is gone";
    findings.push({
      ratchet: ANDROID_EXPOVIEW_RATCHET_ID,
      file,
      line: 1,
      detail: `allowlist entry ${entry.className} in ${ANDROID_EXPOVIEW_ALLOWLIST_FILE} ${status}: remove it`,
    });
  }
  return findings;
}

export function listAndroidModuleKotlinFiles(repoRoot: string): string[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "apps/mobile/modules"],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const unique = new Set<string>();
  for (const entry of raw.split("\0")) {
    if (!entry || !isAndroidModuleKotlinSource(entry)) continue;
    try {
      if (NodeFS.statSync(NodePath.join(repoRoot, entry)).isFile()) unique.add(entry);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
  }
  return [...unique].sort();
}

export function measureAndroidExpoViewRatchet(
  repoRoot: string,
  allowlist: readonly AndroidExpoViewAllowlistEntry[] = ANDROID_EXPOVIEW_ALLOWLIST,
): RatchetFinding[] {
  const files = listAndroidModuleKotlinFiles(repoRoot);
  const present = new Set(files);
  const violations: ExpoViewViolation[] = [];
  for (const file of files) {
    const text = NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    violations.push(...findAndroidExpoViewViolations(file, text));
  }
  return evaluateAndroidExpoViewFindings(violations, allowlist, (file) => present.has(file));
}

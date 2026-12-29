import ts from "typescript";
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import type { RatchetFinding, RatchetId } from "./ratchets.ts";
import { SPAWN_GUARD_ALLOWLIST } from "./spawn-guard-allowlist.ts";
import { LIFTED_WEB_FILES } from "./web-lift-manifest.ts";

export const MAX_FILE_LINES = 1000;
/** Giant files: one more ratchet so splitting a 10k+ line file shows even when its parts stay over 1000. */
export const GIANT_FILE_LINES = 5000;

export const CODE_FILE_PATTERN = /\.[cm]?[jt]sx?$/u;
export const DECLARATION_FILE_PATTERN = /\.d\.[cm]?ts$/u;
const TEST_CODE_PATTERN =
  /(?:\.(?:test|spec)\.[cm]?[jt]sx?$)|(?:(?:^|\/)(?:test|tests|testUtils|testing|__tests__)\/)/u;
export const GENERATED_PATTERN =
  /(?:(?:^|\/)_?generated\/)|(?:\.(?:gen|generated|graphql)\.[cm]?[jt]sx?$)/u;
export const IGNORED_DIRS_PATTERN =
  /(?:^|\/)(?:dist|dist-electron|node_modules|build|coverage|\.vite-plus)\//u;
const AUTHORED_ROOT_PATTERN =
  /^(?:apps\/(?:web|desktop)|packages|scripts)\//u;

export function normalizeRepoPath(filePath: string): string {
  return filePath.replaceAll("\\", "/").replace(/^\.\//u, "");
}

export function isTestCode(filePath: string): boolean {
  return TEST_CODE_PATTERN.test(normalizeRepoPath(filePath));
}

export function isWebCode(filePath: string): boolean {
  return normalizeRepoPath(filePath).startsWith("apps/web/");
}

/**
 * Seam modules that hold an adapted GOAT 1 lift instead of GOAT 2 authored code: the adapted lifts moved out of the deleted
 * web copy of packages/client-runtime (devlog 2026-12-08-v1-packages-mirror-cleanup-phase3). They stay outside the
 * code budget, as the rest of the lifted tree does; a seam leaves the budget only when it is listed here, where a reviewer
 * sees the exemption. (Until Stage 3 graduated the lift lock, a "bridge:" line in scripts/v1-lift.d also pinned each
 * file's bytes: docs/PROVENANCE.md "Lift lock graduated".)
 */
export const MIGRATED_LIFT_SEAM_FILES: ReadonlySet<string> = new Set([
  // Part 13 P13-3 moved these four out of the retired runtime-overrides folder unchanged (imports and headers aside): the
  // device stream beside its WebGL frame renderer, the provider skills and the decision inbox atoms to the web kit.
  "apps/web/src/device/frame.ts",
  "apps/web/src/device/stream.ts",
  "apps/web/src/lib/providerSkills.ts",
  "apps/web/src/lib/decisionInboxAtoms.ts",
  // The three.js phone viewer; Part 13 P13-2 moved it unchanged (imports aside) to the web's phone feature.
  "apps/web/src/features/phone/viewer/phoneViewer.ts",
  // Web-only GOAT 1 modules moved unchanged (relative imports aside) out of the lifted packages, which sit outside the
  // budget, when Stage 3 PR-5 retired the package bridges (devlog 2026-12-11-stage3-pr5-remove-package-bridges); Part 13
  // P13-2 moved the device viewer modules to the phone feature and the theme CSS sanitizer to lib/ the same way.
  ...[
    "androidFoldScene", "deviceFraming", "deviceMotion", "deviceViewSnap", "duoScene", "duoSnap", "duoViewer", "model",
    "modelScene", "phoneInteraction", "phoneScene", "renderScheduler", "screenshot", "shapeProfile",
  ].map((name) => `apps/web/src/features/phone/viewer/${name}.ts`),
  "apps/web/src/lib/themeCssSanitizer.ts",
]);

/**
 * Seam folders holding the body of an adapted GOAT 1 lift split into modules, which leave the code budget as they did
 * inside their lifted file: a folder leaves it only when it is listed here, where a reviewer sees the exemption. (The
 * "split:" lines of the retired scripts/v1-lift.d also pinned their bytes.)
 */
export const LIFT_SPLIT_SEAM_FOLDERS: ReadonlySet<string> = new Set([
  // MessagesTimeline.logic.ts row logic (devlog 2026-12-08-split-messages-timeline-logic).
  "apps/web/src/timeline/messages-timeline/",
]);

/**
 * The lifted GOAT 1 workspace package files (formerly packages/v1/<pkg>), outside the code budget like the rest of the
 * lift: the list frozen in scripts/lifted-v1-package-files.json, not the folders, so a new or split file in
 * packages/(contracts|shared|pen-protocol) is budgeted (Part 13 P13-0).
 */
export const LIFTED_V1_PACKAGE_FILES_JSON = "scripts/lifted-v1-package-files.json";
export const LIFTED_V1_PACKAGE_FILES: ReadonlySet<string> = new Set(
  Object.entries(
    (
      JSON.parse(
        NodeFS.readFileSync(NodePath.join(NodePath.dirname(fileURLToPath(import.meta.url)), "../..", LIFTED_V1_PACKAGE_FILES_JSON), "utf8"),
      ) as { files: Record<string, string[]> }
    ).files,
  ).flatMap(([dir, files]) => files.map((file) => dir + file)),
);

export function isBudgetedFile(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (!CODE_FILE_PATTERN.test(file) || DECLARATION_FILE_PATTERN.test(file)) return false;
  if (!AUTHORED_ROOT_PATTERN.test(file)) return false;
  if (IGNORED_DIRS_PATTERN.test(file) || GENERATED_PATTERN.test(file)) return false;
  // The lifted GOAT 1 trees (docs/PROVENANCE.md "Lift lock graduated") stay outside the budget: the packages, and the
  // web files apps/web/v1-lift-manifest.json lists as lifted. The seam files it lists are GOAT 2 authored and stay in scope.
  if (LIFTED_V1_PACKAGE_FILES.has(file)) return false;
  if (LIFTED_WEB_FILES.has(file)) return false;
  if (MIGRATED_LIFT_SEAM_FILES.has(file)) return false;
  for (const folder of LIFT_SPLIT_SEAM_FOLDERS) {
    if (file.startsWith(folder)) return false;
  }
  return true;
}

export function countLines(text: string): number {
  let lines = 0;
  for (let index = text.indexOf("\n"); index !== -1; index = text.indexOf("\n", index + 1)) {
    lines++;
  }
  return text.length > 0 && !text.endsWith("\n") ? lines + 1 : lines;
}

export function scriptKindFor(filePath: string): ts.ScriptKind {
  const lower = filePath.toLowerCase();
  if (lower.endsWith(".tsx")) return ts.ScriptKind.TSX;
  if (lower.endsWith(".jsx")) return ts.ScriptKind.JSX;
  if (lower.endsWith(".js") || lower.endsWith(".mjs") || lower.endsWith(".cjs")) {
    return ts.ScriptKind.JS;
  }
  return ts.ScriptKind.TS;
}

// Mask Rust comments and literals without changing offsets or line numbers. Nested block
// comments and raw strings are common in Rust source and must not look like macros.
interface RustSourceCache {
  readonly text: string;
  masked?: string;
  maskedKeepStrings?: string;
  testSpans?: Array<[number, number]>;
  prodMask?: string;
  prodMaskKeepStrings?: string;
  prodCode?: string;
}

let cachedRustSource: RustSourceCache | undefined;

function rustCacheFor(text: string): RustSourceCache {
  if (cachedRustSource?.text === text) return cachedRustSource;
  cachedRustSource = { text };
  return cachedRustSource;
}

const CHAR_LITERAL_HEAD = /^(?:b)?'(?:\\.|[^'\\\n])'/u;

function maskRustUncached(text: string, keepStrings: boolean): string {
  const len = text.length;
  const parts: string[] = [];
  let copied = 0;
  const blank = (a: number, b: number) => {
    if (a > copied) parts.push(text.slice(copied, a));
    const seg = text.slice(a, b);
    parts.push(seg.includes("\n") ? seg.replace(/[^\n]/g, " ") : " ".repeat(b - a));
    copied = b;
  };
  for (let i = 0; i < len;) {
    const start = i;
    const c = text.charCodeAt(i);
    if (c === 47 /* / */) {
      const next = text.charCodeAt(i + 1);
      if (next === 47 /* / */) {
        i = text.indexOf("\n", i + 2);
        if (i < 0) i = len;
        blank(start, i);
        continue;
      }
      if (next === 42 /* * */) {
        i += 2;
        let depth = 1;
        while (i < len && depth) {
          const ch = text.charCodeAt(i);
          if (ch === 47 && text.charCodeAt(i + 1) === 42) { depth++; i += 2; }
          else if (ch === 42 && text.charCodeAt(i + 1) === 47) { depth--; i += 2; }
          else i++;
        }
        if (depth) throw new Error("unterminated Rust block comment");
        blank(start, i);
        continue;
      }
    } else if (c === 114 /* r */ || ((c === 98 /* b */ || c === 99 /* c */) && text.charCodeAt(i + 1) === 114)) {
      let j = c === 114 ? i + 1 : i + 2;
      const hashStart = j;
      while (j < len && j - hashStart < 255 && text.charCodeAt(j) === 35 /* # */) j++;
      if (j < len && text.charCodeAt(j) === 34 /* " */) {
        const hashes = j - hashStart;
        const end = hashes === 0 ? '"' : '"' + "#".repeat(hashes);
        const close = text.indexOf(end, j + 1);
        if (close < 0) throw new Error("unterminated Rust raw string");
        i = close + end.length;
        if (!keepStrings) blank(start, i);
        continue;
      }
    }
    if (c === 34 /* " */ || ((c === 98 /* b */ || c === 99 /* c */) && text.charCodeAt(i + 1) === 34)) {
      if (c !== 34) i++;
      i++;
      let closed = false;
      while (i < len) {
        const ch = text.charCodeAt(i);
        if (ch === 92 /* \ */) i += 2;
        else if (ch === 34 /* " */) { i++; closed = true; break; }
        else i++;
      }
      if (!closed) throw new Error("unterminated Rust string");
      if (!keepStrings) blank(start, i);
      continue;
    }
    // A character literal, unlike a lifetime, has a closing apostrophe.
    if (c === 39 /* ' */ || (c === 98 /* b */ && text.charCodeAt(i + 1) === 39)) {
      const ch = CHAR_LITERAL_HEAD.exec(text.slice(i, i + 8));
      if (ch) { i += ch[0].length; blank(start, i); continue; }
    }
    i++;
  }
  if (copied === 0) return text;
  if (copied < len) parts.push(text.slice(copied));
  return parts.join("");
}

function maskRust(text: string, keepStrings = false): string {
  const cache = rustCacheFor(text);
  if (keepStrings) {
    return (cache.maskedKeepStrings ??= maskRustUncached(text, true));
  }
  return (cache.masked ??= maskRustUncached(text, false));
}

/**
 * An `all(...)` cfg predicate with `test` as one of its own top-level terms, so it holds only in test builds. Terms
 * may nest one level of parentheses (`all(test, not(windows))`); `test` inside a nested term (`all(not(test), unix)`,
 * `all(unix, any(test, feature = "x"))`) does not count, as those predicates also hold outside test builds.
 */
const CFG_ALL_TEST = String.raw`all\s*\((?:(?:[^()]|\([^()]*\))*,)?\s*test\s*(?:,(?:[^()]|\([^()]*\))*)?\)`;

/** [start, end) offsets of each #[cfg(test)] / #[test] mod or fn item, found with comments and literals masked. */
export function rustTestItemSpans(text: string): Array<[number, number]> {
  const cache = rustCacheFor(text);
  if (cache.testSpans !== undefined) return cache.testSpans.slice();
  const code = maskRust(text);
  const cfg = new RegExp(
    String.raw`#\s*\[\s*(?:cfg\s*\(\s*(?:test|${CFG_ALL_TEST})\s*\)|(?:\w+::)*test)\s*\]\s*(?:(?:#\s*\[[^\]]*\]\s*)*)(?:(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?(?:mod|fn)\s+\w+[^;{]*)([;{])`,
    "gu",
  );
  const spans: Array<[number, number]> = [];
  for (const m of code.matchAll(cfg)) {
    let end = (m.index ?? 0) + m[0].length;
    if (m[1] === "{") { let depth = 1; while (end < code.length && depth) { if (code[end] === "{") depth++; else if (code[end] === "}") depth--; end++; } if (depth) throw new Error("unterminated Rust test item"); }
    spans.push([m.index ?? 0, end]);
  }
  cache.testSpans = spans;
  return spans.slice();
}

export function rustProductionMask(text: string, keepStrings = false): string {
  const cache = rustCacheFor(text);
  const existing = keepStrings ? cache.prodMaskKeepStrings : cache.prodMask;
  if (existing !== undefined) return existing;
  const base = maskRust(text, keepStrings);
  const spans = rustTestItemSpans(text);
  let result = base;
  if (spans.length > 0) {
    const out = base.split("");
    for (const [start, end] of spans) {
      for (let i = start; i < end; i++) if (text[i] !== "\n") out[i] = " ";
    }
    result = out.join("");
  }
  if (keepStrings) cache.prodMaskKeepStrings = result;
  else cache.prodMask = result;
  return result;
}

const CFG_TEST = String.raw`#\s*\[\s*cfg\s*\(\s*(?:test|${CFG_ALL_TEST})\s*\)\s*\]`;
// rustTestItemSpans covers #[cfg(test)] mod and fn items; the attribute also gates impls, statics, uses, blocks,
// statements, fields and match arms. Each runs to its first top-level ; or , (outside generics), to the close of its
// last top-level {} block, or to the bracket that closes around it. A < opens generics only after :: or a type name
// (HashMap<u8, u8>), so a comparison (a<b) never hides the comma that ends a match arm or field.
function rustCfgTestRegionEnd(code: string, start: number): number {
  let depth = 0;
  let angles = 0;
  for (let i = start; i < code.length; i++) {
    const c = code[i];
    if (c === "<" && depth === 0 && /(?:::|\b[A-Z]\w*)$/u.test(code.slice(Math.max(0, i - 64), i)) && !/[\s=]/u.test(code[i + 1] ?? "")) angles++;
    else if (c === ">" && angles > 0 && !/[-=]/u.test(code[i - 1] ?? "")) angles--;
    else if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") {
      if (depth === 0) return i;
      depth--;
      if (depth === 0 && c === "}") {
        let next = i + 1;
        while (next < code.length && /\s/u.test(code[next] ?? "")) next++;
        if (!/^(?:else\b|[.?;,])/u.test(code.slice(next, next + 8))) return i + 1;
      }
    } else if (depth === 0 && (c === ";" || (c === "," && angles === 0))) return i + 1;
  }
  return code.length;
}

/** Production Rust code with every #[cfg(test)] region blanked as well (rustProductionMask keeps those beside mod and fn). */
export function rustProductionCode(text: string): string {
  const cache = rustCacheFor(text);
  if (cache.prodCode !== undefined) return cache.prodCode;
  const code = rustProductionMask(text);
  const matches = [...code.matchAll(new RegExp(CFG_TEST + String.raw`(?:\s*#\s*\[[^\]]*\])*`, "gu"))];
  if (matches.length === 0) {
    cache.prodCode = code;
    return code;
  }
  const out = code.split("");
  for (const m of matches) {
    for (let i = m.index ?? 0, end = rustCfgTestRegionEnd(code, i + m[0].length); i < end; i++) if (out[i] !== "\n") out[i] = " ";
  }
  cache.prodCode = out.join("");
  return cache.prodCode;
}

/** `.unwrap()` and `.expect(` calls: `unwrap_or`, `unwrap_or_else`, `unwrap_or_default`, `expect_err` are other methods. */
const UNWRAP_OR_EXPECT = /\.\s*(?:unwrap\s*\(\s*\)|expect\s*\()/gu;
/** Panic sites in production Rust under crates/<crate>/src; files loaded only by #[cfg(test)] mod are dropped by rustTestOnlyFiles. */
export function rustUnwrapExpectFindings(file: string, text: string): RatchetFinding[] {
  if (!isProductionRust(file) || !/^crates\/[^/]+\/src\//u.test(normalizeRepoPath(file))) return [];
  const findings: RatchetFinding[] = [];
  addMatches(findings, file, rustProductionCode(text), UNWRAP_OR_EXPECT, "rust-production-unwrap-expect");
  return findings;
}

export interface RustModuleDeclaration {
  /**
   * The files `mod name;` may load: `#[path]`, or `name.rs` and `name/mod.rs` beside or under the declaring file. For a
   * declaration inside an inline module or a body, only the file name (`name.rs`, `name/mod.rs` or the #[path] base name).
   */
  readonly candidates: readonly string[];
  /** Gated by #[cfg(test)] or #[cfg(all(.., test, ..))], so the module is built only for tests. */
  readonly test: boolean;
  /** Declared inside an inline module or a body: its candidates only keep matching files production (rustTestOnlyFiles). */
  readonly inline: boolean;
}

/** The `mod name;` declarations of one file. src/bin/*.rs, lib.rs, main.rs and mod.rs own the folder they sit in. */
export function rustModuleDeclarations(filePath: string, text: string): RustModuleDeclaration[] {
  const file = normalizeRepoPath(filePath);
  const code = maskRust(text);
  const testSpans = rustTestItemSpans(text);
  const dir = NodePath.posix.dirname(file);
  const root = /(?:^|\/)(?:mod|lib|main)\.rs$/u.test(file) || /^crates\/[^/]+\/src\/bin\/[^/]+\.rs$/u.test(file);
  const own = root ? dir : file.replace(/\.rs$/u, "");
  const declarations: RustModuleDeclaration[] = [];
  let depth = 0;
  let scanned = 0;
  for (const m of code.matchAll(/((?:#\s*\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?\bmod\s+(\w+)\s*;/gu)) {
    for (; scanned < (m.index ?? 0); scanned++) depth += code[scanned] === "{" ? 1 : code[scanned] === "}" ? -1 : 0;
    const attributes = text.slice(m.index, (m.index ?? 0) + (m[1] ?? "").length);
    const path = /#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]/u.exec(attributes)?.[1];
    const inline = depth !== 0;
    const at = m.index ?? 0;
    declarations.push({
      candidates: inline
        ? (path ? [NodePath.posix.basename(path)] : [`${m[2]}.rs`, `${m[2]}/mod.rs`])
        : (path ? [NodePath.posix.normalize(`${dir}/${path}`)] : [`${own}/${m[2]}.rs`, `${own}/${m[2]}/mod.rs`]),
      test: new RegExp(CFG_TEST, "u").test(m[1] ?? "") || testSpans.some(([start, end]) => at >= start && at < end),
      inline,
    });
  }
  return declarations;
}

const RUST_SOURCE = /^crates\/[^/]+\/src\/.*\.rs$/u;
const isRustTestSource = (file: string): boolean => RUST_SOURCE.test(file) && !isProductionRust(file);

/**
 * Files built only for tests: the targets of #[cfg(test)] `mod name;` declarations and of declarations in test-named
 * files under crates/<crate>/src, and every module those files declare in turn. A file a production module also loads
 * with a plain `mod` stays production; a plain `mod` inside an inline module or a body keeps every file of its crate with
 * that file name production. An integration test under crates/<crate>/tests that #[path]-includes production source is
 * not read at all.
 */
export function rustTestOnlyFiles(modules: ReadonlyMap<string, readonly RustModuleDeclaration[]>): Set<string> {
  const testOnly = new Set<string>();
  const pending = [...modules].flatMap(([file, declarations]) =>
    declarations.filter((d) => !d.inline && (d.test || isRustTestSource(file))).flatMap((d) => d.candidates));
  for (let file = pending.pop(); file !== undefined; file = pending.pop()) {
    if (testOnly.has(file)) continue;
    testOnly.add(file);
    for (const child of modules.get(file) ?? []) if (!child.inline) pending.push(...child.candidates);
  }
  for (let changed = true; changed;) {
    changed = false;
    for (const [file, declarations] of modules) {
      if (isRustTestSource(file) || testOnly.has(file)) continue;
      const crate = /^crates\/[^/]+\/src\//u.exec(file)?.[0] ?? "";
      for (const d of declarations) {
        if (d.test) continue;
        for (const c of d.candidates) {
          if (!d.inline) changed = testOnly.delete(c) || changed;
          else for (const t of testOnly) if (t.startsWith(crate) && t.endsWith(`/${c}`)) changed = testOnly.delete(t) || changed;
        }
      }
    }
  }
  return testOnly;
}

/** Module declarations of the test-named Rust files under crates/<crate>/src, which listBudgetedRepoFiles leaves out. */
export function rustTestSourceModules(repoRoot: string): Map<string, RustModuleDeclaration[]> {
  const listed = NodeChildProcess.execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "crates"], {
    cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
  });
  const modules = new Map<string, RustModuleDeclaration[]>();
  for (const file of listed.split("\0").filter(isRustTestSource)) {
    const text = readRepoFile(repoRoot, file);
    if (text !== undefined && /\bmod\s+\w+\s*;/u.test(text)) modules.set(file, rustModuleDeclarations(file, text));
  }
  return modules;
}

// "Not available yet" placeholders, contractions included ("Device view ... isn't available yet" in V1DeviceTab.tsx
// slipped past the first pattern), with a straight or a curly apostrophe.
export const PLACEHOLDER = /\b(?:(?:not|isn['\u2019]t|aren['\u2019]t) available yet|coming soon)\b/giu;
/**
 * The one home of the refusal texts for options GOAT 2 accepts but has not shipped (`goat2_host_ports::unshipped`).
 * Its texts are written once, as `Self::<Variant> => "..."` match arms, and are not counted there; every
 * `Unshipped::<Variant>` use in production Rust counts instead, so moving a refusal into the enum keeps its count
 * (docs/design/devlog/2026-12-10-unshipped-refusals.md). Any other literal in the home still counts. The file is gone
 * since its last option left (P2-09); the rule stays for an option that brings it back.
 */
export const UNSHIPPED_HOME = "crates/goat2-host-ports/src/unshipped.rs";
const UNSHIPPED_ARM = /\bSelf::[A-Z]\w*\s*=>\s*\{?\s*"[^"]*$/u;
// A variant is CamelCase (`Unshipped::REASON` is not a refusal). `use` items do not count; a file that imports
// variants (`use ...::Unshipped::{Feed, ..}`) counts every bare `Variant.surface()`/`.surface_error()`/`.message()`
// call instead, so an import never folds several refusals into one finding.
const UNSHIPPED_USE = /\bUnshipped::[A-Z][a-z0-9]\w*/gu;
const USE_ITEM = /\buse\b[^;]*;/gu;
const UNSHIPPED_VARIANT_IMPORT = /\buse\b[^;]*\bUnshipped::(?:\{|[A-Z][a-z0-9])/u;
const BARE_VARIANT_CALL = /(?<![\w:])[A-Z][a-z0-9]\w*(?=\s*\.\s*(?:surface_error|surface|message)\s*\()/gu;
function unshippedUses(code: string): RegExpMatchArray[] {
  const imports = UNSHIPPED_VARIANT_IMPORT.test(code);
  const outsideUse = code.replace(USE_ITEM, (item) => " ".repeat(item.length));
  return [...outsideUse.matchAll(UNSHIPPED_USE), ...(imports ? outsideUse.matchAll(BARE_VARIANT_CALL) : [])];
}
function addMatches(findings: RatchetFinding[], file: string, text: string, pattern: RegExp, ratchet: RatchetId): void {
  for (const m of text.matchAll(pattern)) findings.push({ ratchet, file, line: (text.slice(0, m.index).match(/\n/gu)?.length ?? 0) + 1, detail: m[0] });
}

/**
 * Runtime wait states the placeholder phrase matches although nothing is unwired: each names a value that arrives later
 * in a live flow (a window's bounds). An entry exempts
 * one finding, in its own file, on the line that holds its exact sentence; a second copy or any other refusal in the
 * file still counts. The list is exact: an entry whose file or sentence is gone is a finding
 * (`stalePlaceholderWaitStateFindings`, asserted by ratchets.test.ts). Refusals of options that have not shipped never go
 * here (docs/design/devlog/2026-12-09-unwired-stub-placeholders.md).
 */
export const PLACEHOLDER_WAIT_STATES: Readonly<Record<string, readonly { readonly sentence: string; readonly reason: string }[]>> = {
  "crates/goat2-host-cua/src/cua/live_control/plan.rs": [{
    sentence: "Window bounds are not available yet for pointer input.",
    reason: "stale_reference refusal while the admitted window has not reported usable bounds; the next observe supplies them",
  }],
};
/** A placeholder finding with the text the detector matched it in (masked Rust source, or one TS string or JSX text). */
interface PlaceholderHit {
  readonly finding: RatchetFinding;
  readonly scope?: string;
  readonly at?: number;
}
/** Whether the match lies inside one occurrence of `sentence` in the very text it was matched in. */
function insideSentence(hit: PlaceholderHit, sentence: string): boolean {
  if (hit.scope === undefined || hit.at === undefined) return false;
  const end = hit.at + hit.finding.detail.length;
  for (let s = hit.scope.indexOf(sentence); s >= 0 && s <= hit.at; s = hit.scope.indexOf(sentence, s + 1)) {
    if (end <= s + sentence.length) return true;
  }
  return false;
}
function exemptWaitStates(file: string, hits: readonly PlaceholderHit[]): RatchetFinding[] {
  const entries = PLACEHOLDER_WAIT_STATES[normalizeRepoPath(file)] ?? [];
  const used = new Set<number>();
  return hits.filter((hit) => {
    const index = entries.findIndex((entry, i) => !used.has(i) && insideSentence(hit, entry.sentence));
    if (index < 0) return true;
    used.add(index);
    return false;
  }).map((hit) => hit.finding);
}

/** One finding per PLACEHOLDER_WAIT_STATES entry whose file is gone or no longer holds a placeholder match inside its sentence. */
export function stalePlaceholderWaitStateFindings(
  repoRoot: string,
  read: (file: string) => string | undefined = (file) => readRepoFile(repoRoot, file),
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const [file, entries] of Object.entries(PLACEHOLDER_WAIT_STATES)) {
    const text = read(file);
    const hits = text === undefined ? [] : file.endsWith(".rs") ? rustPlaceholderHits(file, text) : placeholderHits(file, text);
    for (const entry of entries) {
      if (hits.some((hit) => insideSentence(hit, entry.sentence))) continue;
      const now = text === undefined ? "the file is gone" : "no placeholder match lies inside it";
      findings.push({ ratchet: "unwired-stub-placeholders", file, line: 1, detail: `PLACEHOLDER_WAIT_STATES lists "${entry.sentence}", ${now}: remove the entry` });
    }
  }
  return findings;
}
function readRepoFile(repoRoot: string, file: string): string | undefined {
  try {
    return NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    throw error;
  }
}
function rustPlaceholderHits(file: string, text: string): PlaceholderHit[] {
  if (!isProductionRust(file)) return [];
  const masked = rustProductionMask(text, true);
  const home = normalizeRepoPath(file) === UNSHIPPED_HOME;
  const literals = [...masked.matchAll(PLACEHOLDER)].filter((m) => !(home && UNSHIPPED_ARM.test(masked.slice(0, m.index))));
  const code = rustProductionMask(text);
  return [...literals, ...unshippedUses(code)].map((m) => ({
    finding: { ratchet: "unwired-stub-placeholders" as const, file, line: (masked.slice(0, m.index).match(/\n/gu)?.length ?? 0) + 1, detail: m[0] },
    scope: masked,
    at: m.index ?? 0,
  })).sort((a, b) => a.at - b.at);
}
export function analyzeRustSource(file: string, text: string): RatchetFinding[] {
  if (!isProductionRust(file)) return [];
  const findings: RatchetFinding[] = exemptWaitStates(file, rustPlaceholderHits(file, text));
  const lines = countLines(text);
  if (lines > MAX_FILE_LINES) findings.push({ ratchet: "rust-file-lines-over-1000", file, line: lines, detail: `${lines} lines (> ${MAX_FILE_LINES})` });
  if (lines > GIANT_FILE_LINES) findings.push({ ratchet: "rust-file-lines-over-5000", file, line: lines, detail: `${lines} lines (> ${GIANT_FILE_LINES})` });
  addMatches(findings, file, rustProductionMask(text), /\b(?:todo|unimplemented)\s*!/gu, "rust-unimplemented-macros");
  const hooks: RatchetFinding[] = [];
  addMatches(hooks, file, rustProductionMask(text), /\bpre_exec\s*\(/gu, "production-pre-exec");
  findings.push(...hooks.slice(PRE_EXEC_ALLOWLIST[normalizeRepoPath(file)]?.maxMatches ?? 0));
  findings.push(...forkOnlyCommandOptions(file, rustProductionMask(text)));
  findings.push(...unlockedSpawnSites(file, rustProductionMask(text)).slice(SPAWN_GUARD_ALLOWLIST[normalizeRepoPath(file)]?.maxMatches ?? 0));
  findings.push(...rustUnwrapExpectFindings(file, text));
  return findings;
}

// Other Command options that make std 1.95 fork and exec instead of posix_spawn (sys/process/unix/unix.rs):
// uid, gid, groups and chroot everywhere, setsid off Linux glibc. Method calls and CommandExt::<option>(..) calls
// count when they pass an argument, so MetadataExt::uid() and the like stay out. Strings and comments are masked.
const FORK_ONLY_COMMAND_OPTION = /(?:\.\s*|\bCommandExt\s*::\s*)(?:uid|gid|groups|chroot|setsid)\s*\(/gu;
function forkOnlyCommandOptions(file: string, code: string): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const m of code.matchAll(FORK_ONLY_COMMAND_OPTION)) {
    const end = (m.index ?? 0) + m[0].length;
    // A getter is called as `()`; a masked string argument is blank but not empty, so it still counts.
    if (code[end] === ")") continue;
    findings.push({ ratchet: "production-pre-exec", file, line: (code.slice(0, m.index).match(/\n/gu)?.length ?? 0) + 1, detail: m[0] });
  }
  return findings;
}

/**
 * One finding per PRE_EXEC_ALLOWLIST entry whose file is gone or holds fewer production pre_exec hooks than its
 * `maxMatches`: the allowlist must match the code exactly, so a removed hook also leaves the list.
 */
export function staleAllowlistFindings(
  repoRoot: string,
  read: (file: string) => string | undefined = (file) => {
    try {
      return NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      throw error;
    }
  },
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const [file, { maxMatches }] of Object.entries(PRE_EXEC_ALLOWLIST)) {
    const text = read(file);
    const found = text === undefined || !isProductionRust(file) ? 0 : [...rustProductionMask(text).matchAll(/\bpre_exec\s*\(/gu)].length;
    if (found < maxMatches) {
      const now = text === undefined ? "the file is gone" : `the file has ${found}`;
      const detail = `PRE_EXEC_ALLOWLIST allows ${maxMatches} pre_exec hook(s), ${now}: lower or remove the entry`;
      findings.push({ ratchet: "production-pre-exec", file, line: 1, detail });
    }
  }
  return findings;
}

// Sites that spawn a child or make a pipe, socketpair or pseudo-terminal. On macOS std/tokio/mio set
// close-on-exec in a second call, and `openpty` never sets it (on any system), so each must run inside
// goat2_engine_api::spawn_guard with its close-on-exec calls (docs/lanes/goat2_spawn_cloexec.md).
// Calls, and paths to the creating functions (a function reference runs wherever it is called).
const SPAWN_OR_DESCRIPTOR = /\.\s*spawn\s*\(\s*\)|\bCommand(?:Ext)?::spawn\b|\b(?:UnixStream|UnixDatagram|Socket)::pair(?:_raw)?\b|\b(?:io|libc|unistd)::pipe\b|(?<!\bfn\s+)\bpipe\s*\(|(?<!\bfn\s+)\bsocketpair\b|(?<!\bfn\s+)\bopenpty\b|(?<!\bfn\s+)\bposix_spawnp?\b/gu;
// Spawn and wait in one call: never guarded, the lock would be held for the child's whole life.
const SPAWN_AND_WAIT = /\.\s*output\s*\(\s*\)|\bCommand(?:Ext)?::(?:output|status)\s*\(/gu;
// `.status()` is also an HTTP response's or a service's: it counts when its statement builds a Command
// or its receiver is named like one (`cmd`, `command`). A Command under another name is left to review.
const STATUS_CALL = /\.\s*status\s*\(\s*\)/gu;
const COMMAND_STATEMENT = /\bCommand::new\s*\(|\.\s*(?:args?|envs?|env_clear|env_remove|current_dir|stdin|stdout|stderr|kill_on_drop|process_group)\s*\(|\b\w*(?:cmd|command)\s*$/iu;

function statementBefore(code: string, index: number): string {
  const start = Math.max(code.lastIndexOf(";", index - 1), code.lastIndexOf("{", index - 1), code.lastIndexOf("}", index - 1));
  return code.slice(start + 1, index);
}
const GUARD_CALL = /\b(?:spawn_locked|create_locked)\s*$/u;
// The guard's argument must be one synchronous closure that runs the site itself, or the creating
// function's path alone (`create_locked(UnixStream::pair)`): an async block, a second closure head or a
// nested `fn` item would run it after the lock is released.
const GUARD_BODY = /^\s*(?:move\s+)?\|[^|]*\|(?<rest>[^]*)$/u;
const PATH_PREFIX = /^\s*(?:[A-Za-z_]\w*\s*::\s*)*$/u;

/** Whether the match at `index..end` runs directly inside a `spawn_locked(` / `create_locked(` call. */
function insideSpawnGuard(code: string, index: number, end: number): boolean {
  let depth = 0;
  for (let i = index - 1; i >= 0; i--) {
    if (code[i] === ")") depth++;
    else if (code[i] === "(") {
      if (depth > 0) { depth--; continue; }
      if (!GUARD_CALL.test(code.slice(Math.max(0, i - 64), i))) continue;
      const before = code.slice(i + 1, index);
      if (PATH_PREFIX.test(before) && /^\s*\)/u.test(code.slice(end))) return true;
      const rest = GUARD_BODY.exec(before)?.groups?.rest;
      return rest !== undefined && !rest.includes("|") && !/\basync\b|\.\s*await\b|\bfn\b/u.test(rest);
    }
  }
  return false;
}

/** Production spawn, pipe and socketpair sites outside the spawn lock, in source order. */
export function unlockedSpawnSites(file: string, code: string): RatchetFinding[] {
  const sites: RatchetFinding[] = [];
  // A `use` declaration only names a function (`use libc::openpty;`), so each one is a range to skip.
  // It starts an item (after `;`, `{`, `}` or the file start, looked behind so back-to-back
  // declarations each match), and its tree holds only paths, braces, commas, `*` and `as`: neither
  // `impl Trait + use <'a>` nor a macro body like `{ use cmd.spawn() };` is one.
  const uses = [...code.matchAll(/(?<=^|[;{}])\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\s*\([^)]*\))?\s+)?use\s[\w:\s{},*]*;/gu)]
    .map(m => [m.index ?? 0, (m.index ?? 0) + m[0].length] as const);
  const inUse = (index: number) => uses.some(([start, end]) => index >= start && index < end);
  addMatches(sites, file, code, SPAWN_AND_WAIT, "unlocked-spawns-and-pipes");
  for (const m of code.matchAll(STATUS_CALL)) {
    if (!COMMAND_STATEMENT.test(statementBefore(code, m.index ?? 0))) continue;
    sites.push({ ratchet: "unlocked-spawns-and-pipes", file, line: (code.slice(0, m.index).match(/\n/gu)?.length ?? 0) + 1, detail: m[0] });
  }
  for (const m of code.matchAll(SPAWN_OR_DESCRIPTOR)) {
    if (inUse(m.index ?? 0) || insideSpawnGuard(code, m.index ?? 0, (m.index ?? 0) + m[0].length)) continue;
    sites.push({ ratchet: "unlocked-spawns-and-pipes", file, line: (code.slice(0, m.index).match(/\n/gu)?.length ?? 0) + 1, detail: m[0] });
  }
  return sites.sort((a, b) => a.line - b.line);
}

/**
 * Production Rust files that may keep a `Command::pre_exec` hook, each capped and with its reason. Any hook makes
 * std fork and exec instead of posix_spawn, and on macOS a fork while another host thread is inside a libSystem
 * once-initializer aborts the child before exec (goat2-engine-acp `process.rs`). Tests may keep theirs. A lane that
 * moves one of these files renames its key in the same commit. The list is exact: a file with fewer hooks than its
 * `maxMatches`, or one that is gone, is a finding too (`staleAllowlistFindings` in ratchets.ts), so a removed hook
 * cannot leave room for a new one.
 */
export const PRE_EXEC_ALLOWLIST: Readonly<Record<string, { readonly maxMatches: number; readonly reason: string }>> = {
  "crates/goat2-host-kit/src/shell_environment.rs": {
    maxMatches: 1,
    reason: "setsid for the login-shell probe: once in main before the runtime; std's setsid also forks on macOS",
  },
  "crates/goat2-engine-acp/src/sign_in.rs": {
    maxMatches: 1,
    reason: "setsid + TIOCSCTTY for the sign-in terminal, only while a person signs in",
  },
  "crates/goat2-engine-claude/src/auth/pty_unix.rs": {
    maxMatches: 1,
    reason: "setsid + TIOCSCTTY for the sign-in terminal, only while a person signs in",
  },
  "crates/goat2-host-cua/src/cua/driver/stdio_start.rs": {
    maxMatches: 1,
    reason: "overlay socket onto fd 3 off macOS: only a test helper runs there; macOS helpers use posix_spawn",
  },
};
export function isProductionRust(file: string): boolean {
  return /^crates\/.*\.rs$/u.test(file) && !isTestCode(file) && !/(?:^|\/)tests?\.rs$/u.test(file) && !/(?:^|\/)(?:target|generated|_generated|build|examples|benches)\//u.test(file) && !/(?:_test|_tests|\.test)\.rs$/u.test(file);
}
export function isProductionApp(file: string): boolean {
  return /^(?:apps|crates)\//u.test(file) && CODE_FILE_PATTERN.test(file) && !DECLARATION_FILE_PATTERN.test(file) && !isTestCode(file) && !IGNORED_DIRS_PATTERN.test(file) && !GENERATED_PATTERN.test(file);
}
export function analyzePlaceholderSource(file: string, text: string, existingSource?: ts.SourceFile): RatchetFinding[] {
  return exemptWaitStates(file, placeholderHits(file, text, existingSource));
}
function placeholderHits(file: string, text: string, existingSource?: ts.SourceFile): PlaceholderHit[] {
  if (!isProductionApp(file)) return [];
  const source = existingSource ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const diagnostics = (source as ts.SourceFile & { parseDiagnostics: readonly ts.Diagnostic[] }).parseDiagnostics;
  const diagnostic = diagnostics[0];
  if (diagnostic) throw new Error(`${file}: parse error: ${ts.flattenDiagnosticMessageText(diagnostic.messageText, " ")}`);
  const findings: PlaceholderHit[] = [];
  const visit = (node: ts.Node): void => {
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node) || ts.isJsxText(node) || ts.isTemplateHead(node) || ts.isTemplateMiddle(node) || ts.isTemplateTail(node)) {
      const start = node.getStart(source);
      const part = text.slice(start, node.end);
      for (const m of part.matchAll(PLACEHOLDER)) findings.push({ finding: { ratchet: "unwired-stub-placeholders", file, line: source.getLineAndCharacterOfPosition(start + (m.index ?? 0)).line + 1, detail: m[0] }, scope: part, at: m.index ?? 0 });
    }
    if (ts.isJsxAttribute(node) && node.name.getText(source) === "snapshot" && node.initializer && ts.isJsxExpression(node.initializer) && node.initializer.expression?.kind === ts.SyntaxKind.NullKeyword) findings.push({ finding: { ratchet: "unwired-stub-placeholders", file, line: source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1, detail: "snapshot={null}" } });
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}

/** A JSX spread whose expression builds an object literal with a title key ({...{ title }}, {...(c ? { title } : {})}):
 * on an intrinsic tag it is a native title tooltip like a title= attribute (native-title-tooltips). Only the paths that
 * end up in the spread object are followed (parentheses, ?:, && || ??, nested spreads): a { title } inside a callback
 * or a nested value never reaches the DOM. A named object (const p = { title }; {...p}) is out of reach of this check. */
export function spreadsLiteralTitle(expression: ts.Expression): boolean {
  if (ts.isParenthesizedExpression(expression) || ts.isAsExpression(expression) || ts.isSatisfiesExpression(expression)) {
    return spreadsLiteralTitle(expression.expression);
  }
  if (ts.isConditionalExpression(expression)) return spreadsLiteralTitle(expression.whenTrue) || spreadsLiteralTitle(expression.whenFalse);
  if (ts.isBinaryExpression(expression)) {
    const kind = expression.operatorToken.kind;
    if (kind === ts.SyntaxKind.AmpersandAmpersandToken) return spreadsLiteralTitle(expression.right);
    if (kind === ts.SyntaxKind.BarBarToken || kind === ts.SyntaxKind.QuestionQuestionToken) {
      return spreadsLiteralTitle(expression.left) || spreadsLiteralTitle(expression.right);
    }
    return false;
  }
  if (!ts.isObjectLiteralExpression(expression)) return false;
  return expression.properties.some((property) =>
    ts.isSpreadAssignment(property)
      ? spreadsLiteralTitle(property.expression)
      : (ts.isPropertyAssignment(property) || ts.isShorthandPropertyAssignment(property)) &&
        (ts.isIdentifier(property.name) || ts.isStringLiteral(property.name)) &&
        property.name.text === "title");
}


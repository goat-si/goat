// Shrink-only static regression guards for SQLite WAL hygiene, SQLite byte-length queries,
// mobile atom retention, sort-comparator date parsing, high-frequency card scans, UniFFI
// listener retain cycles, per-frame RPC reader racing, and unpaused mobile intervals.
//
// Runs fast (~1 s warm across the repository) with pure AST/source scanning (no Rust build).
// Wired into scripts/check-ratchets.ts via scripts/check-perf-guards.ts against
// scripts/perf-guards-allowlist.json.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import {
  isProductionRust,
  isTestCode,
  normalizeRepoPath,
  rustProductionMask,
  scriptKindFor,
} from "./ratchet-source.ts";
import {
  analyzeSqliteGuards,
  extractResolvedRustModuleFunctions,
  isProductionTs,
  maskSwiftOrKotlin,
  type RustFnBlock,
  type SqliteAnalyzeContext,
} from "./perf-guards-sqlite.ts";
import {
  analyzeMobileKeepAliveAtoms,
  analyzeRpcProtocolRaceFirst,
  analyzeSortComparatorDateParse,
  analyzeSyncCallbackCardsScan,
  analyzeUniffiStrongListeners,
  RPC_PROTOCOL_FILE_RE,
  SORT_DATE_PARSE_PREFIXES,
  SYNC_CARDS_SCAN_PREFIXES,
  UNIFFI_MODULE_PREFIX,
} from "./perf-guards-analyzers.ts";
import {
  analyzeMobileUnpausedIntervals,
  MOBILE_INTERVAL_PRIMITIVES,
} from "./perf-guards-intervals.ts";

export {
  analyzeMobileKeepAliveAtoms,
  analyzeMobileUnpausedIntervals,
  analyzeRpcProtocolRaceFirst,
  analyzeSortComparatorDateParse,
  analyzeSqliteGuards,
  analyzeSyncCallbackCardsScan,
  analyzeUniffiStrongListeners,
  maskSwiftOrKotlin,
};

export const PERF_GUARD_IDS = [
  "sqlite-wal-missing-pragmas",
  "sqlite-length-cast-blob",
  "mobile-unbounded-keepalive-atom",
  "sort-comparator-date-parse",
  "sync-callback-cards-scan",
  "uniffi-strong-self-listener",
  "rpc-protocol-racefirst-pull",
  "mobile-unpaused-setinterval",
] as const;

export type PerfGuardId = (typeof PERF_GUARD_IDS)[number];

export const PERF_GUARD_DESCRIPTIONS: Readonly<Record<PerfGuardId, string>> = {
  "sqlite-wal-missing-pragmas":
    "SQLite PRAGMA journal_mode = WAL open sites missing journal_size_limit or auto_vacuum",
  "sqlite-length-cast-blob":
    "SQLite LENGTH(CAST(... AS BLOB)) queries (use octet_length(...) instead)",
  "mobile-unbounded-keepalive-atom":
    "Unbounded Atom.keepAlive inside Atom.family in apps/mobile/src (leaks keys for the session on Hermes)",
  "sort-comparator-date-parse":
    "Raw Date.parse(...) inside .sort()/.toSorted() comparators in packages/client-runtime, apps/mobile, or apps/web",
  "sync-callback-cards-scan":
    "Object.values(cards) scans inside high-frequency sync callbacks (subscribe, watchCards, useSyncExternalStore, useHostSelector, Atom.make, *Delta)",
  "uniffi-strong-self-listener":
    "Strong Swift/Kotlin UniFFI listener retain cycles (subscribe/subscribeActivity with direct self/this instead of a weak proxy) in apps/mobile/modules/goat-pen-rs/",
  "rpc-protocol-racefirst-pull":
    "Effect.raceFirst per-frame reader.pull wrapper in packages/client-runtime/src/rpc/protocol.ts",
  "mobile-unpaused-setinterval":
    "Unpaused setInterval loops in apps/mobile/src hooks/screens without foreground/AppState gating",
};

export const PERF_GUARDS_ALLOWLIST_FILE = "scripts/perf-guards-allowlist.json";

export interface PerfGuardFinding {
  readonly guard: PerfGuardId;
  readonly file: string;
  /** Line-number-independent stable site key so same-file replacements cannot hide behind a count. */
  readonly site: string;
  readonly line: number;
  readonly detail: string;
}

export interface PerfGuardAllowlistEntry {
  readonly file: string;
  readonly site: string;
  readonly reason: string;
}

export interface PerfGuardAllowlist {
  readonly baselineCommit: string;
  readonly guards: Readonly<Record<PerfGuardId, readonly PerfGuardAllowlistEntry[]>>;
}

export interface PerfGuardEvaluation {
  readonly id: PerfGuardId;
  readonly description: string;
  readonly totalFindings: number;
  readonly allowedTotal: number;
  readonly newViolations: readonly PerfGuardFinding[];
  readonly staleEntries: readonly {
    readonly file: string;
    readonly site: string;
    readonly exists: boolean;
  }[];
  readonly status: "pass" | "fail";
}

export interface PerfGuardRepo {
  readonly files: readonly string[];
  read(file: string): string | undefined;
}

export function isPerfGuardCandidateFile(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (file.endsWith(".rs")) return isProductionRust(file);
  if (file.endsWith(".sql")) return /^(?:crates|apps|packages)\//u.test(file) && !isTestCode(file);
  if (file.startsWith(UNIFFI_MODULE_PREFIX) && (file.endsWith(".swift") || file.endsWith(".kt"))) {
    return !/(?:\/tests?\/|Tests?\.swift$|Test\.kt$)/iu.test(file);
  }
  if (/^(?:apps|packages)\//u.test(file)) return isProductionTs(file);
  return false;
}

export function analyzePerfGuardsInFile(
  filePath: string,
  text: string,
  sqliteContext?: SqliteAnalyzeContext,
): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (file.endsWith(".rs") || file.endsWith(".sql")) {
    return analyzeSqliteGuards(file, text, undefined, sqliteContext);
  }
  if (file.endsWith(".swift") || file.endsWith(".kt")) {
    return analyzeUniffiStrongListeners(file, text);
  }
  if (!isProductionTs(file)) return [];

  // Fast substring pre-filter avoids parsing files that cannot trigger any TS guard.
  const maybeSqlite = /journal_mode|length\s*\(/iu.test(text);
  const maybeKeepAlive = file.startsWith("apps/mobile/src/") && text.includes("keepAlive") && text.includes("family");
  const maybeSortDate =
    SORT_DATE_PARSE_PREFIXES.some((p) => file.startsWith(p)) &&
    text.includes("Date.parse") &&
    (text.includes(".sort(") || text.includes(".toSorted("));
  const maybeCardsScan =
    SYNC_CARDS_SCAN_PREFIXES.some((p) => file.startsWith(p)) &&
    text.includes("Object.values") &&
    /cards/iu.test(text);
  const maybeRaceFirst = RPC_PROTOCOL_FILE_RE.test(file) && text.includes("raceFirst");
  const maybeInterval =
    file.startsWith("apps/mobile/src/") &&
    !MOBILE_INTERVAL_PRIMITIVES.has(file) &&
    text.includes("setInterval");

  if (!maybeSqlite && !maybeKeepAlive && !maybeSortDate && !maybeCardsScan && !maybeRaceFirst && !maybeInterval) {
    return [];
  }

  const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const findings: PerfGuardFinding[] = [];
  if (maybeSqlite) findings.push(...analyzeSqliteGuards(file, text, sf));
  if (maybeKeepAlive) findings.push(...analyzeMobileKeepAliveAtoms(file, text, sf));
  if (maybeSortDate) findings.push(...analyzeSortComparatorDateParse(file, text, sf));
  if (maybeCardsScan) findings.push(...analyzeSyncCallbackCardsScan(file, text, sf));
  if (maybeRaceFirst) findings.push(...analyzeRpcProtocolRaceFirst(file, text, sf));
  if (maybeInterval) findings.push(...analyzeMobileUnpausedIntervals(file, text, sf));
  return findings;
}

export function listPerfGuardRepoFiles(repoRoot: string): string[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "crates", "apps", "packages"],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const unique = new Set<string>();
  for (const entry of raw.split("\0")) {
    if (!entry || !isPerfGuardCandidateFile(entry)) continue;
    try {
      if (NodeFS.statSync(NodePath.join(repoRoot, entry)).isFile()) {
        unique.add(entry);
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
  }
  return [...unique].sort();
}

interface RustModuleInfo {
  readonly file: string;
  readonly crateIdent: string;
  readonly modPath: string;
  readonly modStem: string;
  readonly isCrateTopLevel: boolean;
}

interface RustUseItem {
  readonly path: readonly string[];
  readonly alias: string | undefined;
}

function splitTopLevelCommas(input: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (ch === "{") depth++;
    else if (ch === "}" && depth > 0) depth--;
    else if (ch === "," && depth === 0) {
      parts.push(input.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(input.slice(start));
  return parts;
}

function expandRustUseTree(tree: string, prefix: readonly string[] = []): RustUseItem[] {
  const trimmed = tree.trim();
  if (!trimmed || trimmed.startsWith("<")) return [];
  const braceIdx = trimmed.indexOf("{");
  if (braceIdx >= 0) {
    const closeIdx = trimmed.lastIndexOf("}");
    if (closeIdx <= braceIdx) return [];
    const head = trimmed.slice(0, braceIdx).trim().replace(/::$/u, "");
    const headSegs = head
      ? head
          .split("::")
          .map((s) => s.trim())
          .filter(Boolean)
      : [];
    const nextPrefix = [...prefix, ...headSegs];
    const inner = trimmed.slice(braceIdx + 1, closeIdx);
    const out: RustUseItem[] = [];
    for (const part of splitTopLevelCommas(inner)) {
      out.push(...expandRustUseTree(part, nextPrefix));
    }
    return out;
  }
  const asMatch = /^(.*?)\s+as\s+([A-Za-z_][A-Za-z0-9_]*)$/u.exec(trimmed);
  const rawPath = (asMatch ? asMatch[1] : trimmed).trim();
  if (!rawPath || rawPath.includes("<")) return [];
  const alias = asMatch?.[2];
  const segs = rawPath
    .split("::")
    .map((s) => s.trim())
    .filter(Boolean);
  if (segs.length === 0) return [];
  if (segs.length === 1 && segs[0] === "self") {
    return prefix.length > 0 ? [{ path: prefix, alias }] : [];
  }
  return [{ path: [...prefix, ...segs], alias }];
}

function parseRustModuleInfo(filePath: string): RustModuleInfo | undefined {
  const norm = normalizeRepoPath(filePath);
  const m = /^crates\/([^/]+)\/src\/(.+)\.rs$/u.exec(norm);
  if (!m) return undefined;
  const crateDir = m[1];
  const rel = m[2];
  if (!crateDir || !rel || rel === "lib" || rel === "main") return undefined;
  const crateIdent = crateDir.replaceAll("-", "_");
  const modPath = (rel.endsWith("/mod") ? rel.slice(0, -4) : rel).replaceAll("/", "::");
  if (!modPath) return undefined;
  const modStem = modPath.split("::").at(-1);
  if (!modStem) return undefined;
  return {
    file: norm,
    crateIdent,
    modPath,
    modStem,
    isCrateTopLevel: !modPath.includes("::"),
  };
}

export function measurePerfGuards(repo: PerfGuardRepo): Readonly<Record<PerfGuardId, PerfGuardFinding[]>> {
  const byGuard = {} as Record<PerfGuardId, PerfGuardFinding[]>;
  for (const id of PERF_GUARD_IDS) byGuard[id] = [];

  // Index Rust helper modules (same-directory siblings AND cross-crate shared modules under
  // crates/) lazily for files containing WAL opens, so calls like
  // `search/sqlite.rs::configure_auto_vacuum` or `sqlite_space::prefer_incremental(&conn)`
  // verify actual pragma writes inside helper bodies instead of guessing by name.
  const rustFilesByDir = new Map<string, string[]>();
  const rustModulesByCrateAndPath = new Map<string, RustModuleInfo>();
  const rustModulesByStem = new Map<string, RustModuleInfo[]>();
  for (const file of repo.files) {
    if (!file.endsWith(".rs") || !isProductionRust(file)) continue;
    const norm = normalizeRepoPath(file);
    const dir = NodePath.posix.dirname(norm);
    const list = rustFilesByDir.get(dir);
    if (list) list.push(file);
    else rustFilesByDir.set(dir, [file]);

    const modInfo = parseRustModuleInfo(norm);
    if (modInfo !== undefined) {
      rustModulesByCrateAndPath.set(`${modInfo.crateIdent}::${modInfo.modPath}`, modInfo);
      const byStem = rustModulesByStem.get(modInfo.modStem);
      if (byStem) byStem.push(modInfo);
      else rustModulesByStem.set(modInfo.modStem, [modInfo]);
    }
  }
  const rustModuleFnsCache = new Map<string, readonly RustFnBlock[]>();
  const readModuleFns = (filePath: string): readonly RustFnBlock[] => {
    const norm = normalizeRepoPath(filePath);
    let cached = rustModuleFnsCache.get(norm);
    if (cached !== undefined) return cached;
    const text = repo.read(filePath);
    cached =
      text !== undefined && /journal_size_limit|auto_vacuum/iu.test(text)
        ? extractResolvedRustModuleFunctions(text)
        : [];
    rustModuleFnsCache.set(norm, cached);
    return cached;
  };
  const siblingFnsFor = (
    rustFile: string,
    callerText: string,
  ): ReadonlyMap<string, readonly RustFnBlock[]> => {
    const normCaller = normalizeRepoPath(rustFile);
    const dir = NodePath.posix.dirname(normCaller);
    const callerCode = rustProductionMask(callerText, false);
    const callerCrateMatch = /^crates\/([^/]+)\/src\//u.exec(normCaller);
    const callerCrateIdent = callerCrateMatch?.[1]?.replaceAll("-", "_");

    const map = new Map<string, RustFnBlock[]>();
    const addHelper = (key: string, fn: RustFnBlock): void => {
      const list = map.get(key);
      if (list) {
        if (!list.includes(fn)) list.push(fn);
      } else {
        map.set(key, [fn]);
      }
    };

    const sameDirStems = new Set<string>();
    for (const sibling of rustFilesByDir.get(dir) ?? []) {
      const siblingPath = normalizeRepoPath(sibling);
      if (siblingPath === normCaller) continue;
      const modStem = NodePath.posix.basename(siblingPath, ".rs");
      const moduleQualifier = modStem === "mod" ? "super" : modStem;
      sameDirStems.add(moduleQualifier);
      if (!new RegExp(`\\b${moduleQualifier}\\s*::`, "u").test(callerCode)) continue;
      for (const fn of readModuleFns(sibling)) {
        // Only link a sibling helper when the caller imports it from THAT sibling module
        // (`use ...::<mod>::<fn>`, `use ...::<mod>::{..., <fn>, ...}`, or `use ...::<mod>::*` + call)
        // or invokes it qualified (`<mod>::<fn>(`), preventing cross-module same-name collisions.
        const useFromSibling =
          new RegExp(
            `\\buse\\b[^;]*\\b${moduleQualifier}::(?:\\{[^}]*\\b${fn.name}\\b[^}]*\\}|${fn.name}\\b)`,
            "u",
          ).test(callerCode) ||
          (new RegExp(`\\buse\\b[^;]*\\b${moduleQualifier}::\\*`, "u").test(callerCode) &&
            new RegExp(`\\b${fn.name}\\s*\\(`, "u").test(callerCode));
        const qualifiedCall = new RegExp(`\\b${moduleQualifier}::${fn.name}\\s*\\(`, "u").test(
          callerCode,
        );
        if (useFromSibling) addHelper(fn.name, fn);
        if (qualifiedCall) addHelper(`${moduleQualifier}::${fn.name}`, fn);
      }
    }

    // Collect qualified `<qual>::<fn>(` calls in the caller so cross-crate modules only
    // resolve helpers actually invoked under that qualifier.
    const qualifiedCalls = new Map<string, Set<string>>();
    for (const m of callerCode.matchAll(
      /\b([A-Za-z_][A-Za-z0-9_]*)\s*::\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?:::<[^>]*>)?\s*\(/gu,
    )) {
      const qual = m[1];
      const fnName = m[2];
      if (!qual || !fnName) continue;
      let set = qualifiedCalls.get(qual);
      if (set === undefined) {
        set = new Set();
        qualifiedCalls.set(qual, set);
      }
      set.add(fnName);
    }

    // 1. Resolve explicit `use` imports of cross-crate / crate-level helper modules & functions.
    const resolvedQualifiers = new Set<string>(sameDirStems);
    const explicitlyImportedStems = new Set<string>();
    for (const m of callerCode.matchAll(/\buse\s+([^;]+);/gu)) {
      const useBody = m[1];
      if (!useBody) continue;
      for (const item of expandRustUseTree(useBody)) {
        const segs = [...item.path];
        if (segs.length < 2) continue;
        if (segs[0] === "crate" && callerCrateIdent !== undefined) {
          segs[0] = callerCrateIdent;
        }
        const leaf = item.alias ?? segs.at(-1);
        if (leaf && leaf !== "*" && leaf !== "self") {
          explicitlyImportedStems.add(leaf);
        }

        // Module import: `use goat2_thread_store::sqlite_space;` (or `... as alias`)
        const modInfo = rustModulesByCrateAndPath.get(segs.join("::"));
        if (modInfo !== undefined && modInfo.file !== normCaller) {
          const localQual = item.alias ?? modInfo.modStem;
          resolvedQualifiers.add(localQual);
          const called = qualifiedCalls.get(localQual);
          if (called !== undefined && called.size > 0) {
            for (const fn of readModuleFns(modInfo.file)) {
              if (called.has(fn.name)) addHelper(`${localQual}::${fn.name}`, fn);
            }
          }
          continue;
        }

        // Direct item or glob import: `use goat2_thread_store::sqlite_space::{prefer_incremental, *};`
        if (segs.length >= 3) {
          const parentInfo = rustModulesByCrateAndPath.get(segs.slice(0, -1).join("::"));
          const importedItem = segs.at(-1);
          if (parentInfo !== undefined && parentInfo.file !== normCaller && importedItem) {
            for (const fn of readModuleFns(parentInfo.file)) {
              if (importedItem === "*") {
                if (new RegExp(`\\b${fn.name}\\s*\\(`, "u").test(callerCode)) {
                  addHelper(fn.name, fn);
                }
              } else if (fn.name === importedItem) {
                addHelper(item.alias ?? fn.name, fn);
              }
            }
          }
        }
      }
    }

    // 2. Resolve fully qualified inline calls (`goat2_thread_store::sqlite_space::prefer_incremental(`
    // or `crate::sqlite_space::prefer_incremental(`).
    for (const m of callerCode.matchAll(
      /\b([A-Za-z_][A-Za-z0-9_]*(?:\s*::\s*[A-Za-z_][A-Za-z0-9_]*){2,})\s*(?:::<[^>]*>)?\s*\(/gu,
    )) {
      const full = m[1];
      if (!full) continue;
      const segs = full.split(/\s*::\s*/u);
      if (segs.length < 3) continue;
      if (segs[0] === "crate" && callerCrateIdent !== undefined) {
        segs[0] = callerCrateIdent;
      }
      const fnName = segs.at(-1);
      const modQual = segs.at(-2);
      const modInfo = rustModulesByCrateAndPath.get(segs.slice(0, -1).join("::"));
      if (modInfo !== undefined && modInfo.file !== normCaller && fnName && modQual) {
        resolvedQualifiers.add(modQual);
        for (const fn of readModuleFns(modInfo.file)) {
          if (fn.name === fnName) addHelper(`${modQual}::${fn.name}`, fn);
        }
      }
    }

    // 3. Fallback for unqualified-crate `<mod>::<fn>(` calls (e.g. re-exported or prelude-imported
    // shared module like `sqlite_space::prefer_incremental(&conn)`), ONLY when no same-dir sibling,
    // local `mod <qual>`, or explicit `use <other_crate>::...::<qual>` shadows it AND there is a
    // unique crate-top-level `crates/*/src/<qual>.rs` (or `/src/<qual>/mod.rs`) in the workspace.
    for (const [qual, calledFns] of qualifiedCalls) {
      if (resolvedQualifiers.has(qual) || explicitlyImportedStems.has(qual)) continue;
      if (new RegExp(`\\bmod\\s+${qual}\\b`, "u").test(callerCode)) continue;
      const candidates = (rustModulesByStem.get(qual) ?? []).filter(
        (m) => m.isCrateTopLevel && m.file !== normCaller,
      );
      if (candidates.length !== 1) continue;
      const target = candidates[0];
      if (!target) continue;
      for (const fn of readModuleFns(target.file)) {
        if (calledFns.has(fn.name)) addHelper(`${qual}::${fn.name}`, fn);
      }
    }

    return map;
  };

  for (const file of repo.files) {
    if (!isPerfGuardCandidateFile(file)) continue;
    const text = repo.read(file);
    if (text === undefined) continue;
    const sqliteContext =
      file.endsWith(".rs") && /journal_mode/iu.test(text)
        ? { siblingRustFns: siblingFnsFor(file, text) }
        : undefined;
    for (const finding of analyzePerfGuardsInFile(file, text, sqliteContext)) {
      byGuard[finding.guard].push(finding);
    }
  }
  return byGuard;
}

export function evaluatePerfGuards(
  measured: Readonly<Record<PerfGuardId, readonly PerfGuardFinding[]>>,
  allowlist: PerfGuardAllowlist,
  fileExists: (file: string) => boolean,
): PerfGuardEvaluation[] {
  return PERF_GUARD_IDS.map((id) => {
    const findings = measured[id] ?? [];
    const entries = allowlist.guards[id] ?? [];

    const allowedSites = new Set<string>();
    const duplicateEntries: PerfGuardFinding[] = [];
    for (const entry of entries) {
      const file = normalizeRepoPath(entry.file);
      if (allowedSites.has(entry.site)) {
        duplicateEntries.push({
          guard: id,
          file,
          site: entry.site,
          line: 1,
          detail: `Duplicate allowlist site ${entry.site} in ${PERF_GUARDS_ALLOWLIST_FILE}`,
        });
      }
      allowedSites.add(entry.site);
    }

    const foundSites = new Set<string>();
    const newViolations: PerfGuardFinding[] = [...duplicateEntries];
    const sortedFindings = [...findings].sort(
      (a, b) => a.file.localeCompare(b.file) || a.line - b.line || a.site.localeCompare(b.site),
    );
    for (const finding of sortedFindings) {
      if (!allowedSites.has(finding.site) || foundSites.has(finding.site)) {
        newViolations.push(finding);
      }
      foundSites.add(finding.site);
    }

    const staleEntries: Array<{
      readonly file: string;
      readonly site: string;
      readonly exists: boolean;
    }> = [];
    for (const entry of entries) {
      const file = normalizeRepoPath(entry.file);
      if (!foundSites.has(entry.site)) {
        staleEntries.push({
          file,
          site: entry.site,
          exists: fileExists(file),
        });
      }
    }

    const status = newViolations.length > 0 || staleEntries.length > 0 ? "fail" : "pass";

    return {
      id,
      description: PERF_GUARD_DESCRIPTIONS[id],
      totalFindings: findings.length,
      allowedTotal: entries.length,
      newViolations,
      staleEntries,
      status,
    };
  });
}

/**
 * Produce a shrunk allowlist matching current sites. Throws if any guard has a new/unlisted
 * violation (shrink-only: never adds new sites or swaps one site for another).
 */
export function shrinkPerfGuardAllowlist(
  measured: Readonly<Record<PerfGuardId, readonly PerfGuardFinding[]>>,
  allowlist: PerfGuardAllowlist,
  fileExists: (file: string) => boolean,
): PerfGuardAllowlist {
  const evaluations = evaluatePerfGuards(measured, allowlist, fileExists);
  const raised = evaluations.filter((e) => e.newViolations.length > 0);
  if (raised.length > 0) {
    const summary = raised
      .map((e) => `${e.id} (+${e.newViolations.length} new violation(s))`)
      .join("; ");
    throw new Error(`refusing to raise perf-guard allowlist for ${summary}; fix the regressions instead`);
  }

  const guards = {} as Record<PerfGuardId, PerfGuardAllowlistEntry[]>;
  for (const id of PERF_GUARD_IDS) {
    const presentSites = new Set((measured[id] ?? []).map((f) => f.site));
    const kept: PerfGuardAllowlistEntry[] = [];
    for (const entry of allowlist.guards[id] ?? []) {
      if (presentSites.has(entry.site)) {
        kept.push({
          file: normalizeRepoPath(entry.file),
          site: entry.site,
          reason: entry.reason,
        });
      }
    }
    guards[id] = kept.sort((a, b) => a.site.localeCompare(b.site));
  }
  return {
    baselineCommit: allowlist.baselineCommit,
    guards,
  };
}

export function allowlistFromMeasured(
  measured: Readonly<Record<PerfGuardId, readonly PerfGuardFinding[]>>,
  baselineCommit: string,
  reasonFor: (finding: PerfGuardFinding) => string,
): PerfGuardAllowlist {
  const guards = {} as Record<PerfGuardId, PerfGuardAllowlistEntry[]>;
  for (const id of PERF_GUARD_IDS) {
    const bySite = new Map<string, PerfGuardFinding>();
    for (const f of measured[id] ?? []) {
      if (!bySite.has(f.site)) bySite.set(f.site, f);
    }
    guards[id] = [...bySite.values()]
      .sort((a, b) => a.site.localeCompare(b.site))
      .map((finding) => ({
        file: finding.file,
        site: finding.site,
        reason: reasonFor(finding),
      }));
  }
  return { baselineCommit, guards };
}

export function formatPerfGuardReport(
  evaluations: readonly PerfGuardEvaluation[],
  elapsedMs: number,
  verbose = false,
): string {
  const lines = [`Performance regression guards (${PERF_GUARDS_ALLOWLIST_FILE}, ${elapsedMs} ms):`];
  for (const e of evaluations) {
    const label = e.status === "fail" ? "FAIL" : "PASS";
    lines.push(
      `  [${label.padEnd(4)}] ${e.id.padEnd(32)} ${String(e.totalFindings).padStart(3)} / ${String(e.allowedTotal).padStart(3)}  ${e.description}`,
    );
    for (const v of e.newViolations) {
      lines.push(`      + NEW ${v.file}:${v.line} [${v.site}]: ${v.detail}`);
    }
    for (const s of e.staleEntries) {
      const why = !s.exists ? "file removed" : "site now compliant";
      lines.push(`      - STALE ${s.site} (${why}) — remove entry`);
    }
    if (verbose && e.status === "pass" && e.totalFindings > 0) {
      lines.push(`      (all ${e.totalFindings} site(s) accounted for in shrink-only allowlist)`);
    }
  }
  if (evaluations.some((e) => e.staleEntries.length > 0) && !evaluations.some((e) => e.newViolations.length > 0)) {
    lines.push(
      "",
      "Allowlist entries shrank! Run `node scripts/check-perf-guards.ts --shrink` to lock in the improvement.",
    );
  } else if (evaluations.some((e) => e.newViolations.length > 0)) {
    lines.push(
      "",
      "Performance regression guard failed: fix the new violation(s). The allowlist is shrink-only.",
    );
  }
  return lines.join("\n");
}

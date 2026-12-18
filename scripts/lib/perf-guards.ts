// Shrink-only static regression guards for SQLite WAL hygiene, SQLite byte-length queries,
// mobile atom retention, sort-comparator date parsing, high-frequency card scans, UniFFI
// listener retain cycles, per-frame RPC reader racing, and unpaused mobile intervals.
//
// Runs fast (<2 s across the repository) with pure AST/source scanning (no Rust build).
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
  scriptKindFor,
} from "./ratchet-source.ts";
import {
  analyzeMobileKeepAliveAtoms,
  analyzeMobileUnpausedIntervals,
  analyzeRpcProtocolRaceFirst,
  analyzeSortComparatorDateParse,
  analyzeSqliteGuards,
  analyzeSyncCallbackCardsScan,
  analyzeUniffiStrongListeners,
  isProductionTs,
  maskSwiftOrKotlin,
  MOBILE_INTERVAL_PRIMITIVES,
  RPC_PROTOCOL_FILE_RE,
  SORT_DATE_PARSE_PREFIXES,
  SYNC_CARDS_SCAN_PREFIXES,
  UNIFFI_MODULE_PREFIX,
} from "./perf-guards-analyzers.ts";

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
  readonly line: number;
  readonly detail: string;
}

export interface PerfGuardAllowlistEntry {
  readonly file: string;
  readonly count: number;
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
    readonly allowed: number;
    readonly actual: number;
    readonly exists: boolean;
  }[];
  readonly status: "pass" | "fail";
}

export interface PerfGuardRepo {
  readonly files: readonly string[];
  read(file: string): string | undefined;
}


// ---------------------------------------------------------------------------
// Whole-repo runner, shrink-only allowlist evaluation, and formatting
// ---------------------------------------------------------------------------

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

export function analyzePerfGuardsInFile(filePath: string, text: string): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (file.endsWith(".rs") || file.endsWith(".sql")) {
    return analyzeSqliteGuards(file, text);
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

export function measurePerfGuards(repo: PerfGuardRepo): Readonly<Record<PerfGuardId, PerfGuardFinding[]>> {
  const byGuard = Object.fromEntries(
    PERF_GUARD_IDS.map((id) => [id, [] as PerfGuardFinding[]]),
  ) as Record<PerfGuardId, PerfGuardFinding[]>;

  for (const file of repo.files) {
    if (!isPerfGuardCandidateFile(file)) continue;
    const text = repo.read(file);
    if (text === undefined) continue;
    for (const finding of analyzePerfGuardsInFile(file, text)) {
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

    const findingsByFile = new Map<string, PerfGuardFinding[]>();
    for (const f of findings) {
      const list = findingsByFile.get(f.file);
      if (list) list.push(f);
      else findingsByFile.set(f.file, [f]);
    }

    const allowedByFile = new Map<string, number>();
    const duplicateEntries: PerfGuardFinding[] = [];
    for (const entry of entries) {
      const file = normalizeRepoPath(entry.file);
      if (allowedByFile.has(file)) {
        duplicateEntries.push({
          guard: id,
          file,
          line: 1,
          detail: `Duplicate allowlist entry for ${file} in ${PERF_GUARDS_ALLOWLIST_FILE}`,
        });
      }
      allowedByFile.set(file, entry.count);
    }

    const newViolations: PerfGuardFinding[] = [...duplicateEntries];
    for (const [file, list] of [...findingsByFile.entries()].sort(([a], [b]) => a.localeCompare(b))) {
      const allowed = allowedByFile.get(file) ?? 0;
      if (list.length > allowed) {
        const sorted = [...list].sort((a, b) => a.line - b.line);
        newViolations.push(...sorted.slice(allowed));
      }
    }

    const staleEntries: Array<{
      readonly file: string;
      readonly allowed: number;
      readonly actual: number;
      readonly exists: boolean;
    }> = [];
    for (const entry of entries) {
      const file = normalizeRepoPath(entry.file);
      const actual = findingsByFile.get(file)?.length ?? 0;
      if (entry.count <= 0 || actual < entry.count) {
        staleEntries.push({
          file,
          allowed: entry.count,
          actual,
          exists: fileExists(file),
        });
      }
    }

    const allowedTotal = entries.reduce((sum, e) => sum + e.count, 0);
    const status = newViolations.length > 0 || staleEntries.length > 0 ? "fail" : "pass";

    return {
      id,
      description: PERF_GUARD_DESCRIPTIONS[id],
      totalFindings: findings.length,
      allowedTotal,
      newViolations,
      staleEntries,
      status,
    };
  });
}

/**
 * Produce a shrunk allowlist matching current counts. Throws if any guard has a new or increased
 * violation (shrink-only: never raises counts or adds new files).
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
    const counts = new Map<string, number>();
    for (const f of measured[id] ?? []) {
      counts.set(f.file, (counts.get(f.file) ?? 0) + 1);
    }
    const nextEntries: PerfGuardAllowlistEntry[] = [];
    for (const entry of allowlist.guards[id] ?? []) {
      const file = normalizeRepoPath(entry.file);
      const actual = counts.get(file) ?? 0;
      if (actual > 0) {
        nextEntries.push({
          file,
          count: Math.min(entry.count, actual),
          reason: entry.reason,
        });
      }
    }
    guards[id] = nextEntries.sort((a, b) => a.file.localeCompare(b.file));
  }
  return {
    baselineCommit: allowlist.baselineCommit,
    guards,
  };
}

export function allowlistFromMeasured(
  measured: Readonly<Record<PerfGuardId, readonly PerfGuardFinding[]>>,
  baselineCommit: string,
  reasonFor: (id: PerfGuardId, file: string, findings: readonly PerfGuardFinding[]) => string,
): PerfGuardAllowlist {
  const guards = {} as Record<PerfGuardId, PerfGuardAllowlistEntry[]>;
  for (const id of PERF_GUARD_IDS) {
    const byFile = new Map<string, PerfGuardFinding[]>();
    for (const f of measured[id] ?? []) {
      const list = byFile.get(f.file);
      if (list) list.push(f);
      else byFile.set(f.file, [f]);
    }
    guards[id] = [...byFile.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([file, list]) => ({
        file,
        count: list.length,
        reason: reasonFor(id, file, list),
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
      lines.push(`      + NEW ${v.file}:${v.line}: ${v.detail}`);
    }
    for (const s of e.staleEntries) {
      const why = !s.exists ? "file removed" : s.actual === 0 ? "now compliant (0 findings)" : `shrunk (${s.allowed} -> ${s.actual})`;
      lines.push(`      - STALE ${s.file}: allowlist has ${s.allowed}, ${why} — remove/shrink entry`);
    }
    if (verbose && e.status === "pass" && e.totalFindings > 0) {
      lines.push(`      (all ${e.totalFindings} finding(s) accounted for in shrink-only allowlist)`);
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

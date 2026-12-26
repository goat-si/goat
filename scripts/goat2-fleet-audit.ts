#!/usr/bin/env node
// Read-only 7-point GOAT 2 fleet health audit script (macOS + Linux).
// Usage: node scripts/goat2-fleet-audit.ts [--json] [--home <dir>] [--install-prefix <dir>] [--no-live-procs] [--fail-on-error]
// Strictly read-only: never writes/vacuums ~/.goat2, never kills processes, never prints secrets/tokens/env/raw argv.
import { execFileSync } from "node:child_process";
import { closeSync, existsSync, lstatSync, openSync, readdirSync, readFileSync, readSync, statSync } from "node:fs";
import { homedir, hostname } from "node:os";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

export type AuditStatus = "PASS" | "WARN" | "FAIL";
export type SubCheckStatus = AuditStatus | "SKIPPED";
export type ProcessRole =
  | "goat2-host" | "goat2-pen" | "memory-embed-worker"
  | "electron-main" | "electron-renderer" | "electron-gpu"
  | "antigravity-acp" | "chrome_crashpad_handler" | "goat2-activate";

export interface Finding { readonly severity: AuditStatus; readonly code: string; readonly message: string; }
export interface AuditCheckResult<TMetrics> {
  readonly id: string; readonly title: string; readonly status: AuditStatus;
  readonly findings: readonly Finding[]; readonly metrics: TMetrics;
}
export interface ProcessSample {
  readonly pid: number; readonly ppid: number; readonly cpuPercent: number; readonly rssBytes: number;
  readonly role: ProcessRole; readonly fdCount: number | null; readonly nofileSoft: number | null; readonly threadCount: number | null;
}
export interface SqliteDbAudit {
  readonly name: string; readonly exists: boolean; readonly bytes: number; readonly status: SubCheckStatus;
  readonly autoVacuum: number | null; readonly pageCount: number | null; readonly freelistCount: number | null;
  readonly pageSize: number | null; readonly freelistRatio: number | null; readonly reclaimableBytes: number | null;
  readonly note?: string;
}
export interface StorageInput {
  readonly dirBytes: Readonly<Record<string, number>>; readonly crashDumpCount: number; readonly crashDumpBytes: number;
  readonly sqliteDbs: readonly SqliteDbAudit[]; readonly sqliteCliAvailable: boolean;
  readonly staleUsageLedgerJsonBytes: number | null; readonly hasUsageLedgerSqlite: boolean;
}
export interface PenInput {
  readonly penProcesses: readonly ProcessSample[]; readonly daemonEmfileCount: number; readonly daemonStormCount: number;
  readonly pushRelayPresent: boolean; readonly pushRelayValid: boolean; readonly pushRelayHasBaseUrl: boolean;
  readonly pushRelaySealV1Enabled: boolean | null; readonly hostLog503Count: number; readonly hostLog4408Count: number;
  readonly hostLog4429Count: number; readonly hostLog4430Count: number; readonly helloRefusalCount: number;
}
export interface PendingApprovalSummary {
  readonly exists: boolean; readonly valid: boolean; readonly itemCount: number; readonly oldestAtMs: number | null;
}
export interface FileFreshness { readonly exists: boolean; readonly bytes: number; readonly mtimeMs: number | null; }
export interface EpisodicLayoutSummary {
  readonly exists: boolean; readonly dateDirCount: number; readonly mdShardCount: number;
  readonly legacyJsonlCount: number; readonly malformedEntryCount: number;
}
export interface MemoryDreamInput {
  readonly nowMs: number; readonly settingsPresent: boolean; readonly memoryEnabled: boolean | null;
  readonly memoryDreamEnabled: boolean | null; readonly memoryDreamRequireL1Approval: boolean | null;
  readonly pendingL1: PendingApprovalSummary; readonly memoryMd: FileFreshness; readonly userMd: FileFreshness;
  readonly episodic: EpisodicLayoutSummary;
}
export interface StallSummary {
  readonly actorCount: number; readonly eventLoopCount: number; readonly autoSettleCount: number;
  readonly memoryWarningCount: number; readonly memoryLimitCount: number; readonly pressureCount: number; readonly maxPollMs: number;
}
export interface CpuStallsInput { readonly processes: readonly ProcessSample[]; readonly stalls24h: StallSummary; }
export interface ElectronInput {
  readonly desktopDirExists: boolean; readonly mainProcesses: readonly ProcessSample[];
  readonly rendererProcesses: readonly ProcessSample[]; readonly gpuProcesses: readonly ProcessSample[];
  readonly orphanedCrashpadCount: number; readonly localStorageBytes: number; readonly hasCardsV2: boolean;
  readonly hasCardsV2Refused: boolean; readonly watchdogRenderersZero24h: number; readonly childProcessGone24h: number;
}
export interface HostHealthInput {
  readonly hostProcesses: readonly ProcessSample[]; readonly embedWorkers: readonly ProcessSample[];
  readonly panicCount24h: number; readonly sqliteBusyCount24h: number;
  readonly openraftWarnCount24h: number; readonly leakedActivateShellCount: number;
}
export interface WorktreePreviewSummary {
  readonly exists: boolean; readonly valid: boolean; readonly stuckCount: number; readonly oldestStuckStartedAtMs: number | null;
}
export interface AutoUpdateInput {
  readonly nowMs: number; readonly runningVersion: string | null; readonly installedVersions: readonly string[];
  readonly stableCurrentVersion: string | null; readonly updateRollbackFailures: number;
  readonly updateRestartSecRefusals: number; readonly updateErrors: number;
  readonly autoUpdateStateFailures: number; readonly worktreePreview: WorktreePreviewSummary;
}
export interface HostLogCounts {
  readonly count503: number; readonly count4408: number; readonly count4429: number; readonly count4430: number;
  readonly helloRefusals: number; readonly panics: number; readonly sqliteBusy: number; readonly openraftWarns: number;
}
export interface RunAuditOptions {
  readonly homeDir: string; readonly installPrefix: string; readonly nowMs?: number; readonly skipLiveProcs?: boolean;
}
export interface FleetAuditReport {
  readonly schemaVersion: 1; readonly auditedAt: string; readonly host: string; readonly platform: string;
  readonly arch: string; readonly homeDir: string; readonly durationMs: number; readonly overall: AuditStatus;
  readonly counts: { readonly pass: number; readonly warn: number; readonly fail: number; readonly skipped: number };
  readonly checks: {
    readonly storage: AuditCheckResult<StorageInput>; readonly pen: AuditCheckResult<PenInput>;
    readonly memory: AuditCheckResult<MemoryDreamInput>; readonly cpuAndStalls: AuditCheckResult<CpuStallsInput>;
    readonly electron: AuditCheckResult<ElectronInput>; readonly host: AuditCheckResult<HostHealthInput>;
    readonly autoUpdate: AuditCheckResult<AutoUpdateInput>;
  };
}

const KIB = 1024, MIB = 1024 * KIB, GIB = 1024 * MIB;
const HOUR_MS = 3_600_000, DAY_MS = 24 * HOUR_MS, MAX_LOG_TAIL_BYTES = 2 * MIB;
const SHELL_NAMES = new Set(["sh", "bash", "dash", "zsh"]);
const HOST_BINS = new Set(["goat2-host", "goat2-host.exe"]);
const PEN_BINS = new Set(["goat2-pen", "goat2-dev-pen", "goat2-pen-rust", "goat2-dev-pen-rust"]);

export function maxStatus(a: AuditStatus, b: AuditStatus): AuditStatus {
  return a === "FAIL" || b === "FAIL" ? "FAIL" : a === "WARN" || b === "WARN" ? "WARN" : "PASS";
}

export function deriveStatus(findings: readonly Finding[]): AuditStatus {
  let status: AuditStatus = "PASS";
  for (const f of findings) status = maxStatus(status, f.severity);
  return status;
}

export function formatBytes(bytes: number): string {
  if (bytes >= GIB) return `${(bytes / GIB).toFixed(2)} GiB`;
  if (bytes >= MIB) return `${(bytes / MIB).toFixed(1)} MiB`;
  if (bytes >= KIB) return `${(bytes / KIB).toFixed(1)} KiB`;
  return `${bytes} B`;
}

const REDACT_KEY_PATTERN = new RegExp(`((?:${["token", "secret", "password", "apikey", "api_key", "credential"].join("|")})\\s*[:=]\\s*)[^\\s,;'"&]+`, "gi");

/** Redacts potential bearer tokens, API keys, and credentialed URLs from text before display. */
export function redactText(input: string): string {
  return input
    .replace(/Bearer\s+[A-Za-z0-9._~+/-]+=*/gi, "Bearer [REDACTED]")
    .replace(REDACT_KEY_PATTERN, "$1[REDACTED]")
    .replace(/([a-z][a-z0-9+.-]*:\/\/)[^/\s@]+@/gi, "$1[REDACTED]@");
}

function add(findings: Finding[], severity: AuditStatus, code: string, message: string): void {
  findings.push({ severity, code, message });
}

function addBound(
  findings: Finding[], value: number, warnAt: number, failAt: number, code: string,
  formatMsg: (severity: "WARN" | "FAIL", limit: number) => string, strictGt = false,
): void {
  if (strictGt ? value > failAt : value >= failAt) add(findings, "FAIL", code, formatMsg("FAIL", failAt));
  else if (strictGt ? value > warnAt : value >= warnAt) add(findings, "WARN", code, formatMsg("WARN", warnAt));
}

function parseJsonObject(text: string): Record<string, unknown> | null {
  try {
    const parsed: unknown = JSON.parse(text);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

function isOlderThanCutoff(line: string, cutoffMs: number): boolean {
  const goMatch = /^(\d{4})\/(\d{2})\/(\d{2})\s+(\d{2}:\d{2}:\d{2})\b/.exec(line);
  if (goMatch) {
    const ts = Date.parse(`${goMatch[1]}-${goMatch[2]}-${goMatch[3]}T${goMatch[4]}Z`);
    return Number.isFinite(ts) && ts < cutoffMs;
  }
  const spaceIdx = line.indexOf(" ");
  if (spaceIdx <= 10 || spaceIdx >= 40) return false;
  const ts = Date.parse(line.slice(0, spaceIdx));
  return Number.isFinite(ts) && ts < cutoffMs;
}

/** Builds a strictly read-only, immutable SQLite file URI that never creates -wal/-shm sidecars. */
export function toReadonlySqliteUri(dbPath: string): string {
  const abs = resolve(dbPath).replaceAll("\\", "/");
  const encoded = encodeURI(abs).replaceAll("?", "%3F").replaceAll("#", "%23");
  return `file:${encoded}?mode=ro&immutable=1`;
}

/** Counts only numeric open file descriptors (`f0`, `f12`, ...) from `lsof -Fn`, ignoring `fcwd`/`ftxt`/`frtd`. */
export function parseLsofFdCount(stdout: string): number {
  let count = 0;
  for (const line of stdout.split("\n")) {
    if (/^f\d+$/.test(line.trim())) count++;
  }
  return count;
}

/** Extracts failure count from `auto-update.json` `failures` (real schema: `Record<string, number>`, or scalar fallback). */
export function parseAutoUpdateFailures(raw: unknown): number {
  if (typeof raw === "number" && Number.isFinite(raw)) return raw;
  if (raw && typeof raw === "object" && !Array.isArray(raw)) {
    let maxVal = 0;
    for (const v of Object.values(raw as Record<string, unknown>)) {
      if (typeof v === "number" && Number.isFinite(v) && v > maxVal) maxVal = v;
    }
    return maxVal;
  }
  return 0;
}

/** Classifies a process command + args into a closed GOAT ecosystem role; discards raw args. */
export function classifyProcessRole(comm: string, args: string): ProcessRole | null {
  const trimmedArgs = args.trim();
  const lowerComm = basename(comm.trim()).toLowerCase();
  const lowerArgs = trimmedArgs.toLowerCase();
  const firstBase = basename(trimmedArgs.split(/\s+/)[0] ?? "").toLowerCase();
  const exeSegment = (trimmedArgs.split(/\s+-|\s+(?:serve|up|acp)\b/i)[0] ?? trimmedArgs).trim();
  const exeBase = basename(exeSegment).toLowerCase();

  if ((SHELL_NAMES.has(lowerComm) || SHELL_NAMES.has(firstBase) || lowerComm === "goat2-activate" || exeBase === "goat2-activate") &&
      /\bgoat2-activate\b/.test(lowerArgs)) return "goat2-activate";
  if ((lowerComm === "chrome_crashpad_handler" || firstBase === "chrome_crashpad_handler" || exeBase === "chrome_crashpad_handler") &&
      (/(?:goat2|goat 2|\.goat2)/.test(lowerArgs) || lowerArgs === "chrome_crashpad_handler")) return "chrome_crashpad_handler";
  const isHostBin = HOST_BINS.has(lowerComm) || HOST_BINS.has(firstBase) || HOST_BINS.has(exeBase);
  if (isHostBin && lowerArgs.includes("--memory-embed-worker")) return "memory-embed-worker";
  if (isHostBin) return lowerArgs.includes("--chrome-native-host") || lowerArgs.includes("--terminal-tui") ? null : "goat2-host";
  if (PEN_BINS.has(lowerComm) || PEN_BINS.has(firstBase) || PEN_BINS.has(exeBase)) return "goat2-pen";
  if (
    lowerComm === "agy_acp_server" || firstBase === "agy_acp_server" || exeBase === "agy_acp_server" ||
    exeBase === "agy_acp_server.exe" ||
    ((lowerComm === "agy" || lowerComm === "antigravity" || firstBase === "agy" || firstBase === "antigravity" || exeBase === "agy" || exeBase === "antigravity") &&
      /\bacp\b/.test(lowerArgs))
  ) return "antigravity-acp";
  const isGoatDesktop =
    lowerComm.startsWith("goat 2") || lowerComm.startsWith("goat2-desktop") ||
    firstBase.startsWith("goat2-desktop") || exeBase.startsWith("goat 2") || exeBase.startsWith("goat2-desktop");
  if (isGoatDesktop) {
    if (lowerArgs.includes("--type=renderer") || lowerArgs.includes("helper (renderer)")) return "electron-renderer";
    if (lowerArgs.includes("--type=gpu-process") || lowerArgs.includes("helper (gpu)")) return "electron-gpu";
    if (!lowerArgs.includes("--type=")) return "electron-main";
  }
  return null;
}

/** Parses `ps -eo pid=,ppid=,pcpu=,rss=,args=` output into classified samples without retaining raw args. */
export function parsePsOutput(
  stdout: string, selfPid = -1,
): readonly Omit<ProcessSample, "fdCount" | "nofileSoft" | "threadCount">[] {
  const samples: Omit<ProcessSample, "fdCount" | "nofileSoft" | "threadCount">[] = [];
  for (const rawLine of stdout.split("\n")) {
    const match = /^(\d+)\s+(\d+)\s+(\d+(?:\.\d+)?)\s+(\d+)\s+(.+)$/.exec(rawLine.trim());
    if (!match) continue;
    const pid = Number(match[1]);
    if (pid === selfPid || !Number.isFinite(pid)) continue;
    const args = match[5] ?? "";
    const role = classifyProcessRole("", args);
    if (!role) continue;
    const cpuPercent = Number(match[3]);
    const rssKiB = Number(match[4]);
    samples.push({
      pid, ppid: Number(match[2]),
      cpuPercent: Number.isFinite(cpuPercent) ? cpuPercent : 0,
      rssBytes: Number.isFinite(rssKiB) ? rssKiB * KIB : 0,
      role,
    });
  }
  return samples;
}

/** Parses Linux `/proc/<pid>/limits` for Max open files soft limit. */
export function parseProcLimitsNofileSoft(text: string): number | null {
  for (const line of text.split("\n")) {
    if (!line.startsWith("Max open files")) continue;
    const tok = line.slice("Max open files".length).trim().split(/\s+/)[0];
    if (!tok) return null;
    if (tok.toLowerCase() === "unlimited") return Number.MAX_SAFE_INTEGER;
    const n = Number(tok);
    return Number.isFinite(n) ? n : null;
  }
  return null;
}

/** Parses Linux `/proc/<pid>/status` for thread count (`Threads: N`). */
export function parseProcStatusThreads(text: string): number | null {
  for (const line of text.split("\n")) {
    if (!line.startsWith("Threads:")) continue;
    const n = Number(line.slice("Threads:".length).trim());
    return Number.isFinite(n) ? n : null;
  }
  return null;
}

/** Parses `sqlite3 -readonly` output of 4 PRAGMAs: auto_vacuum, page_count, freelist_count, page_size. */
export function parseSqlitePragmaOutput(name: string, bytes: number, stdout: string): SqliteDbAudit {
  const lines = stdout.split("\n").map((l) => l.trim()).filter((l) => l.length > 0);
  const autoVacuum = Number(lines[0]);
  const pageCount = Number(lines[1]);
  const freelistCount = Number(lines[2]);
  const pageSize = Number(lines[3]);
  if (![autoVacuum, pageCount, freelistCount, pageSize].every(Number.isFinite)) {
    return {
      name, exists: true, bytes, status: "SKIPPED", autoVacuum: null, pageCount: null,
      freelistCount: null, pageSize: null, freelistRatio: null, reclaimableBytes: null, note: "unparseable sqlite3 pragma output",
    };
  }
  const freelistRatio = pageCount > 0 ? freelistCount / pageCount : 0;
  const reclaimableBytes = freelistCount * pageSize;
  let status: AuditStatus = "PASS";
  if (freelistRatio >= 0.5 && reclaimableBytes >= 50 * MIB) status = "FAIL";
  else if ((freelistRatio >= 0.25 && reclaimableBytes >= 10 * MIB) || (autoVacuum === 0 && bytes >= 100 * MIB && freelistRatio >= 0.15)) {
    status = "WARN";
  }
  return {
    name, exists: true, bytes, status, autoVacuum, pageCount, freelistCount, pageSize,
    freelistRatio: Math.round(freelistRatio * 1000) / 1000, reclaimableBytes,
  };
}

/** Parses `memory/.dream/pending_l1_approval.json` (single item or multi-item envelope). */
export function parsePendingL1Approval(rawJson: string, fallbackMtimeMs: number | null): PendingApprovalSummary {
  const rec = parseJsonObject(rawJson);
  if (!rec) return { exists: true, valid: false, itemCount: 0, oldestAtMs: fallbackMtimeMs };
  const items: unknown[] = Array.isArray(rec.items) ? rec.items : [rec];
  let oldest: number | null = null;
  let validItems = 0;
  for (const item of items) {
    if (!item || typeof item !== "object") continue;
    const obj = item as Record<string, unknown>;
    if (typeof obj.runId === "string" || typeof obj.at === "string") validItems++;
    if (typeof obj.at === "string") {
      const ts = Date.parse(obj.at);
      if (Number.isFinite(ts) && (oldest === null || ts < oldest)) oldest = ts;
    }
  }
  return { exists: true, valid: validItems > 0, itemCount: validItems, oldestAtMs: oldest ?? fallbackMtimeMs };
}

/** Parses `logs/stalls.ndjson` lines within 24h of `nowMs`. */
export function parseStallsNdjson(text: string, nowMs: number): StallSummary {
  const cutoff = nowMs - DAY_MS;
  let actorCount = 0, eventLoopCount = 0, autoSettleCount = 0;
  let memoryWarningCount = 0, memoryLimitCount = 0, pressureCount = 0, maxPollMs = 0;
  for (const line of text.split("\n")) {
    const obj = line.trim() ? parseJsonObject(line) : null;
    if (!obj) continue;
    if (typeof obj.at === "string") {
      const ts = Date.parse(obj.at);
      if (Number.isFinite(ts) && ts < cutoff) continue;
    }
    const kind = typeof obj.kind === "string" ? obj.kind : "";
    if (kind === "actor") {
      actorCount++;
      maxPollMs = Math.max(
        maxPollMs,
        typeof obj.maxPollMs === "number" ? obj.maxPollMs : 0,
        typeof obj.pollMs === "number" ? obj.pollMs : 0,
        typeof obj.ms === "number" ? obj.ms : 0,
      );
    } else if (kind === "event_loop") {
      eventLoopCount++;
      if (typeof obj.ms === "number" && obj.ms > maxPollMs) maxPollMs = obj.ms;
    } else if (kind === "auto_settle_sweep") autoSettleCount++;
    else if (kind === "memory_warning") memoryWarningCount++;
    else if (kind === "memory_limit") memoryLimitCount++;
    else if (kind === "pressure") pressureCount++;
  }
  return { actorCount, eventLoopCount, autoSettleCount, memoryWarningCount, memoryLimitCount, pressureCount, maxPollMs };
}

/** Parses `logs/host.jsonl` within 24h of `nowMs` for Pen, panic, SQLite, and openraft signals. */
export function parseHostJsonl(text: string, nowMs: number): HostLogCounts {
  const cutoff = nowMs - DAY_MS;
  let count503 = 0, count4408 = 0, count4429 = 0, count4430 = 0;
  let helloRefusals = 0, panics = 0, sqliteBusy = 0, openraftWarns = 0;
  for (const line of text.split("\n")) {
    const obj = line.trim() ? parseJsonObject(line) : null;
    if (!obj) continue;
    if (typeof obj.at === "string") {
      const ts = Date.parse(obj.at);
      if (Number.isFinite(ts) && ts < cutoff) continue;
    }
    const level = typeof obj.level === "string" ? obj.level.toLowerCase() : "";
    const category = typeof obj.category === "string" ? obj.category : "";
    const message = typeof obj.message === "string" ? obj.message : "";
    const combined = `${message} ${obj.fields && typeof obj.fields === "object" ? JSON.stringify(obj.fields) : ""}`;
    const isPenContext =
      /(?:pen|mesh|relay)/i.test(category) ||
      /\b(?:pen|relay|uplink|direct|mesh|websocket|close|timeout|busy|overcap|cap)\b/i.test(message);
    if (/\b503\b/.test(combined) && /(?:push|relay|webhook|pen|http|status)/i.test(combined)) count503++;
    if ((level === "warn" || level === "error") && isPenContext) {
      if (/\b4408\b/.test(message)) count4408++;
      if (/\b4429\b/.test(message)) count4429++;
      if (/\b4430\b/.test(message)) count4430++;
    }
    if (/mesh hello refused|peer hello refused|failed its hello|second mesh_hello|pen service goat2 registration was replaced/i.test(message)) helloRefusals++;
    if (/panicked at|fatal runtime error:|panic: runtime error:/i.test(combined)) panics++;
    if (/database is locked|database table is locked|SQLITE_BUSY|SQLITE_LOCKED/i.test(combined)) sqliteBusy++;
    if ((level === "warn" || level === "error") &&
        (category.startsWith("openraft") || /ReplicationCore recv RPCError:|failed to send a heartbeat:|update progress error:|not found in progress tracker/.test(message))) {
      openraftWarns++;
    }
  }
  return { count503, count4408, count4429, count4430, helloRefusals, panics, sqliteBusy, openraftWarns };
}

/** Parses plain-text host/service logs (24h window when ISO-prefixed) for panics, SQLite BUSY/LOCKED, and openraft storms. */
export function parsePlainHostLog(
  text: string, nowMs?: number,
): { readonly panics: number; readonly sqliteBusy: number; readonly openraftWarns: number } {
  const cutoff = nowMs !== undefined ? nowMs - DAY_MS : null;
  let panics = 0, sqliteBusy = 0, openraftWarns = 0;
  for (const line of text.split("\n")) {
    if (!line || (cutoff !== null && isOlderThanCutoff(line, cutoff))) continue;
    if (/panicked at|fatal runtime error:|panic: runtime error:/i.test(line)) panics++;
    if (/database is locked|database table is locked|SQLITE_BUSY|SQLITE_LOCKED/i.test(line)) sqliteBusy++;
    if (/openraft::.*(?:WARN|ERROR)|ReplicationCore recv RPCError:|failed to send a heartbeat:|update progress error:/i.test(line)) openraftWarns++;
  }
  return { panics, sqliteBusy, openraftWarns };
}

/** Parses `pen/daemon.log` (24h window when timestamps are present) for EMFILE / os error 24 and uplink/direct storms. */
export function parseDaemonLog(text: string, nowMs?: number): { readonly emfileCount: number; readonly stormCount: number } {
  const cutoff = nowMs !== undefined ? nowMs - DAY_MS : null;
  let emfileCount = 0, stormCount = 0;
  for (const line of text.split("\n")) {
    if (!line || (cutoff !== null && isOlderThanCutoff(line, cutoff))) continue;
    if (/EMFILE|os error 24|Too many open files/i.test(line)) emfileCount++;
    if (/\(4409\)|\(handshake rate\)|\(busy\)|aborting with RST/i.test(line)) stormCount++;
  }
  return { emfileCount, stormCount };
}

/** Parses `logs/desktop.log` within 24h of `nowMs` for watchdog `renderers=0` and renderer crashes. */
export function parseDesktopLog(
  text: string, nowMs: number,
): { readonly watchdogRenderersZero: number; readonly childProcessGone: number } {
  const cutoff = nowMs - DAY_MS;
  let watchdogRenderersZero = 0, childProcessGone = 0;
  for (const line of text.split("\n")) {
    if (!line || isOlderThanCutoff(line, cutoff)) continue;
    if (line.includes("low-memory watchdog") && line.includes("renderers=0")) watchdogRenderersZero++;
    if (line.includes("child process gone:")) childProcessGone++;
  }
  return { watchdogRenderersZero, childProcessGone };
}

/** Parses `auto-update.log` (24h window when timestamps are present) for systemd RestartSec / rollback / update failures. */
export function parseAutoUpdateLog(text: string, nowMs?: number): {
  readonly rollbackFailures: number; readonly restartSecRefusals: number; readonly updateErrors: number;
} {
  const cutoff = nowMs !== undefined ? nowMs - DAY_MS : null;
  let rollbackFailures = 0, restartSecRefusals = 0, updateErrors = 0;
  for (const line of text.split("\n")) {
    if (!line || (cutoff !== null && isOlderThanCutoff(line, cutoff))) continue;
    if (/rollback failed:|refusing rollback|rollback service did not verify/i.test(line)) rollbackFailures++;
    if (/service or host changed after stop; refusing change/i.test(line) ||
        (/RestartSec/i.test(line) && /(?:fail|error|refus|rollback)/i.test(line))) restartSecRefusals++;
    if (/Service update failed:|update failed:|updated service did not verify|updated service reports unexpected version/i.test(line)) updateErrors++;
  }
  return { rollbackFailures, restartSecRefusals, updateErrors };
}

/** Parses `worktree-cleanup-preview.json` for entries stuck at `seenAt: null`. */
export function parseWorktreeCleanupPreview(rawJson: string): WorktreePreviewSummary {
  const rec = parseJsonObject(rawJson);
  if (!rec) return { exists: true, valid: false, stuckCount: 0, oldestStuckStartedAtMs: null };
  let stuckCount = 0;
  let oldest: number | null = null;
  if (rec.entries && typeof rec.entries === "object" && !Array.isArray(rec.entries)) {
    for (const val of Object.values(rec.entries as Record<string, unknown>)) {
      if (!val || typeof val !== "object") continue;
      const entry = val as Record<string, unknown>;
      if (entry.seenAt === null && entry.confirmed !== true) {
        stuckCount++;
        if (typeof entry.startedAt === "number" && (oldest === null || entry.startedAt < oldest)) oldest = entry.startedAt;
      }
    }
  } else if (rec.seenAt === null && rec.confirmed !== true) {
    const planned = Array.isArray(rec.planned) ? rec.planned.length : 1;
    if (planned > 0) {
      stuckCount = planned;
      if (typeof rec.startedAt === "number") oldest = rec.startedAt;
    }
  }
  return { exists: true, valid: true, stuckCount, oldestStuckStartedAtMs: oldest };
}

// ---------- Pure 7-Dimension Evaluators ----------

export function evaluateStorage(input: StorageInput): AuditCheckResult<StorageInput> {
  const findings: Finding[] = [];
  const limits: readonly [string, number, number][] = [
    ["providers/antigravity", 2 * GIB, 5 * GIB], ["threads", 2 * GIB, 5 * GIB], ["worktrees", 10 * GIB, 25 * GIB],
    ["desktop", 1 * GIB, 3 * GIB], ["desktop/Cache", 512 * MIB, 1536 * MIB], ["cache/repo-map", 512 * MIB, 1536 * MIB],
  ];
  for (const [key, warnB, failB] of limits) {
    const bytes = input.dirBytes[key] ?? 0;
    addBound(findings, bytes, warnB, failB, `storage.dir.${key}`, (_s, lim) => `${key} is ${formatBytes(bytes)} (>= ${formatBytes(lim)})`);
  }
  if (input.crashDumpCount >= 10 || input.crashDumpBytes >= 500 * MIB) {
    add(findings, "FAIL", "storage.crash_dumps", `${input.crashDumpCount} crash dumps (${formatBytes(input.crashDumpBytes)}) under crashes/pending`);
  } else if (input.crashDumpCount >= 1 || input.crashDumpBytes >= 50 * MIB) {
    add(findings, "WARN", "storage.crash_dumps", `${input.crashDumpCount} crash dump(s) (${formatBytes(input.crashDumpBytes)}) under crashes/pending`);
  }
  for (const db of input.sqliteDbs) {
    if (!db.exists || db.status === "SKIPPED" || db.status === "PASS") continue;
    const pct = db.freelistRatio !== null ? `${Math.round(db.freelistRatio * 100)}%` : "n/a";
    add(findings, db.status, `storage.sqlite.${db.name}`, `${db.name} (${formatBytes(db.bytes)}): freelist ${pct}, reclaimable ${formatBytes(db.reclaimableBytes ?? 0)}, auto_vacuum=${String(db.autoVacuum)}`);
  }
  if (input.hasUsageLedgerSqlite && input.staleUsageLedgerJsonBytes !== null && input.staleUsageLedgerJsonBytes >= MIB) {
    add(findings, "WARN", "storage.stale_usage_ledger_json", `stale usage-ledger-cursor.json (${formatBytes(input.staleUsageLedgerJsonBytes)}) coexists with usage-ledger-cursor.sqlite3`);
  }
  return { id: "storage", title: "Storage & Compression", status: deriveStatus(findings), findings, metrics: input };
}

export function evaluatePenConnectivity(input: PenInput): AuditCheckResult<PenInput> {
  const findings: Finding[] = [];
  for (const proc of input.penProcesses) {
    if (proc.nofileSoft !== null) {
      if (proc.nofileSoft <= 512) add(findings, "FAIL", "pen.nofile_cap", `goat2-pen (pid ${proc.pid}) RLIMIT_NOFILE soft cap is ${proc.nofileSoft} (<= 512)`);
      else if (proc.nofileSoft < 4096) add(findings, "WARN", "pen.nofile_cap", `goat2-pen (pid ${proc.pid}) RLIMIT_NOFILE soft cap is ${proc.nofileSoft} (< 4096)`);
      if (proc.fdCount !== null && proc.nofileSoft > 0) {
        addBound(findings, proc.fdCount / proc.nofileSoft, 0.75, 0.9, "pen.fd_exhaustion", (_s, lim) =>
          `goat2-pen (pid ${proc.pid}) open FDs ${proc.fdCount}/${proc.nofileSoft} (>= ${Math.round(lim * 100)}%)`);
      }
    } else if (proc.fdCount !== null && proc.fdCount >= 200) {
      add(findings, "WARN", "pen.fd_count_high", `goat2-pen (pid ${proc.pid}) has ${proc.fdCount} open FDs (RLIMIT_NOFILE soft cap unavailable)`);
    }
  }
  if (input.daemonEmfileCount > 0) add(findings, "FAIL", "pen.daemon_emfile", `pen/daemon.log recorded ${input.daemonEmfileCount} EMFILE / os error 24 event(s)`);
  if (input.daemonStormCount >= 10) add(findings, "WARN", "pen.daemon_storm", `pen/daemon.log recorded ${input.daemonStormCount} reconnect/busy/4409 storm lines`);
  if (input.pushRelayPresent && (!input.pushRelayValid || !input.pushRelayHasBaseUrl)) {
    add(findings, "WARN", "pen.push_relay_invalid", "push-relay.json exists but is invalid or missing baseUrl");
  }
  if (input.hostLog4430Count > 0) add(findings, "FAIL", "pen.code_4430", `host.jsonl recorded ${input.hostLog4430Count} Pen 4430 (monthly cap exceeded) event(s) in 24h`);
  const errorStorm = input.hostLog503Count + input.hostLog4408Count + input.hostLog4429Count;
  addBound(findings, errorStorm, 5, 50, "pen.error_storm", () =>
    `host.jsonl recorded ${errorStorm} Pen/push errors in 24h (503=${input.hostLog503Count}, 4408=${input.hostLog4408Count}, 4429=${input.hostLog4429Count})`);
  addBound(findings, input.helloRefusalCount, 3, 20, "pen.hello_refusal_storm", () =>
    `host.jsonl recorded ${input.helloRefusalCount} Pen hello refusals in 24h`);
  return { id: "pen", title: "Pen / Mobile Connectivity", status: deriveStatus(findings), findings, metrics: input };
}

export function evaluateMemoryDreaming(input: MemoryDreamInput): AuditCheckResult<MemoryDreamInput> {
  const findings: Finding[] = [];
  if (input.pendingL1.exists) {
    if (!input.pendingL1.valid) {
      add(findings, "WARN", "memory.pending_l1_malformed", "memory/.dream/pending_l1_approval.json exists but could not be parsed");
    } else if (input.pendingL1.oldestAtMs !== null) {
      const ageMs = Math.max(0, input.nowMs - input.pendingL1.oldestAtMs);
      const ageHours = (ageMs / HOUR_MS).toFixed(1);
      if (ageMs > DAY_MS) add(findings, "FAIL", "memory.pending_l1_stale", `pending L1 dream approval (${input.pendingL1.itemCount} item(s)) stuck for ${ageHours}h (> 24h)`);
      else add(findings, "WARN", "memory.pending_l1_waiting", `pending L1 dream approval (${input.pendingL1.itemCount} item(s)) waiting for ${ageHours}h`);
    }
  }
  if (input.memoryDreamRequireL1Approval === true && input.pendingL1.exists) {
    add(findings, "WARN", "memory.l1_approval_gate_blocking", "settings.json has memoryDreamRequireL1Approval=true while L1 dream approval is pending");
  }
  for (const [label, file] of [["MEMORY.md", input.memoryMd], ["USER.md", input.userMd]] as const) {
    if (!file.exists) continue;
    if (file.bytes === 0) add(findings, "WARN", `memory.empty_${label.toLowerCase()}`, `memory/${label} exists but is empty (0 B)`);
    else if (file.mtimeMs !== null && (input.nowMs - file.mtimeMs) / DAY_MS > 30) {
      add(findings, "WARN", `memory.stale_${label.toLowerCase()}`, `memory/${label} last updated ${Math.floor((input.nowMs - file.mtimeMs) / DAY_MS)}d ago (> 30d)`);
    }
  }
  addBound(findings, input.episodic.malformedEntryCount, 1, 10, "memory.episodic_layout", () =>
    `memory/episodic has ${input.episodic.malformedEntryCount} malformed shard/directory entries`);
  if (input.episodic.legacyJsonlCount > 0) {
    add(findings, "WARN", "memory.episodic_legacy_jsonl", `memory/episodic still contains ${input.episodic.legacyJsonlCount} legacy .jsonl shard(s)`);
  }
  return { id: "memory", title: "Memory & Dreaming Auto-Apply", status: deriveStatus(findings), findings, metrics: input };
}

export function evaluateCpuAndStalls(input: CpuStallsInput): AuditCheckResult<CpuStallsInput> {
  const findings: Finding[] = [];
  let totalCpu = 0;
  for (const proc of input.processes) {
    totalCpu += proc.cpuPercent;
    addBound(findings, proc.cpuPercent, 50, 90, `cpu.${proc.cpuPercent >= 90 ? "spin" : "high"}.${proc.role}`, (_s, lim) =>
      `${proc.role} (pid ${proc.pid}) CPU is ${proc.cpuPercent.toFixed(1)}% (>= ${lim}%)`);
  }
  addBound(findings, totalCpu, 100, 200, "cpu.ecosystem_total", (_s, lim) => `GOAT ecosystem live CPU total is ${totalCpu.toFixed(1)}% (>= ${lim}%)`);
  const s = input.stalls24h;
  addBound(findings, s.maxPollMs, 1000, 5000, "stalls.max_poll_ms", (_s, lim) => `stalls.ndjson 24h maxPollMs is ${s.maxPollMs}ms (>= ${lim}ms)`);
  const coreStalls = s.actorCount + s.eventLoopCount;
  addBound(findings, coreStalls, 10, 100, "stalls.count_24h", (_s, lim) => `stalls.ndjson recorded ${coreStalls} actor/event_loop stalls in 24h (>= ${lim})`);
  if (s.memoryLimitCount > 0) add(findings, "FAIL", "stalls.memory_limit", `stalls.ndjson recorded ${s.memoryLimitCount} memory_limit event(s) in 24h`);
  else if (s.memoryWarningCount > 0) add(findings, "WARN", "stalls.memory_warning", `stalls.ndjson recorded ${s.memoryWarningCount} memory_warning event(s) in 24h`);
  return { id: "cpuAndStalls", title: "CPU Spin & Stalls", status: deriveStatus(findings), findings, metrics: input };
}

export function evaluateElectronRenderer(input: ElectronInput): AuditCheckResult<ElectronInput> {
  const findings: Finding[] = [];
  const groups: readonly [string, readonly ProcessSample[], number, number][] = [
    ["main", input.mainProcesses, 500 * MIB, 1024 * MIB],
    ["renderer", input.rendererProcesses, 1024 * MIB, 2048 * MIB],
    ["gpu", input.gpuProcesses, 512 * MIB, 1024 * MIB],
  ];
  for (const [label, procs, warnB, failB] of groups) {
    for (const p of procs) {
      addBound(findings, p.rssBytes, warnB, failB, `electron.${label}_rss`, (_s, lim) =>
        `Electron ${label} (pid ${p.pid}) RSS ${formatBytes(p.rssBytes)} (>= ${formatBytes(lim)})`);
    }
  }
  addBound(findings, input.rendererProcesses.length, 4, 10, "electron.renderer_count", (_s, lim) =>
    `${input.rendererProcesses.length} Electron renderer processes running (> ${lim})`, true);
  addBound(findings, input.orphanedCrashpadCount, 1, 3, "electron.orphaned_crashpad", () =>
    `${input.orphanedCrashpadCount} orphaned chrome_crashpad_handler process(es)`);
  addBound(findings, input.localStorageBytes, 50 * MIB, 200 * MIB, "electron.local_storage_size", (_s, lim) =>
    `desktop/Local Storage/leveldb is ${formatBytes(input.localStorageBytes)} (>= ${formatBytes(lim)})`);
  if (input.hasCardsV2Refused) add(findings, "WARN", "electron.cards_v2_refused", "Local Storage contains goat2.cards.v2.*.refused marker");
  addBound(findings, input.watchdogRenderersZero24h, 3, 20, "electron.watchdog_renderers_zero", () =>
    `desktop.log recorded ${input.watchdogRenderersZero24h} watchdog renderers=0 events in 24h`);
  addBound(findings, input.childProcessGone24h, 1, 5, "electron.child_process_gone", () =>
    `desktop.log recorded ${input.childProcessGone24h} child process crash(es) in 24h`);
  return { id: "electron", title: "Electron / Renderer", status: deriveStatus(findings), findings, metrics: input };
}

export function evaluateHostHealth(input: HostHealthInput): AuditCheckResult<HostHealthInput> {
  const findings: Finding[] = [];
  for (const h of input.hostProcesses) {
    addBound(findings, h.rssBytes, 512 * MIB, 1024 * MIB, "host.rss", (_s, lim) => `goat2-host (pid ${h.pid}) RSS is ${formatBytes(h.rssBytes)} (>= ${formatBytes(lim)})`);
    if (h.threadCount !== null) addBound(findings, h.threadCount, 128, 256, "host.threads", (_s, lim) => `goat2-host (pid ${h.pid}) thread count is ${h.threadCount} (>= ${lim})`);
    if (h.fdCount !== null) addBound(findings, h.fdCount, 512, 1024, "host.fds", (_s, lim) => `goat2-host (pid ${h.pid}) open FDs ${h.fdCount} (>= ${lim})`);
  }
  for (const w of input.embedWorkers) {
    addBound(findings, w.rssBytes, 300 * MIB, 500 * MIB, "host.embed_worker_rss", (_s, lim) =>
      `--memory-embed-worker (pid ${w.pid}) RSS is ${formatBytes(w.rssBytes)} (> ${formatBytes(lim)})`, true);
  }
  if (input.panicCount24h > 0) add(findings, "FAIL", "host.panics", `host logs recorded ${input.panicCount24h} panic event(s) in 24h`);
  addBound(findings, input.sqliteBusyCount24h, 1, 10, "host.sqlite_busy", () => `host logs recorded ${input.sqliteBusyCount24h} SQLite BUSY/LOCKED error(s) in 24h`);
  addBound(findings, input.openraftWarnCount24h, 20, 100, "host.openraft_storm", () => `host logs recorded ${input.openraftWarnCount24h} openraft WARN/ERROR lines in 24h`);
  addBound(findings, input.leakedActivateShellCount, 1, 2, "host.leaked_activate_shells", () => `${input.leakedActivateShellCount} goat2-activate shell process(es) running`);
  return { id: "host", title: "GOAT Host Health", status: deriveStatus(findings), findings, metrics: input };
}

export function evaluateAutoUpdateDrift(input: AutoUpdateInput): AuditCheckResult<AutoUpdateInput> {
  const findings: Finding[] = [];
  const latestInstalled = input.installedVersions.length > 0
    ? [...input.installedVersions].sort((a, b) => a.localeCompare(b, undefined, { numeric: true })).at(-1) ?? null
    : null;
  if (input.runningVersion && latestInstalled && input.runningVersion !== latestInstalled) {
    add(findings, "WARN", "autoupdate.version_drift", `running host version ${input.runningVersion} differs from latest installed ${latestInstalled}`);
  }
  if (input.runningVersion && input.stableCurrentVersion && input.runningVersion !== input.stableCurrentVersion) {
    add(findings, "WARN", "autoupdate.stable_copy_drift", `running host version ${input.runningVersion} differs from current/.goat2-version ${input.stableCurrentVersion}`);
  }
  if (input.installedVersions.length > 5) add(findings, "WARN", "autoupdate.stale_versions", `${input.installedVersions.length} version trees retained under versions/ (> 5)`);
  if (input.updateRollbackFailures > 0 || input.updateRestartSecRefusals > 0) {
    add(findings, "FAIL", "autoupdate.rollback_or_restartsec", `auto-update.log shows rollbackFailures=${input.updateRollbackFailures}, restartSecRefusals=${input.updateRestartSecRefusals}`);
  } else if (input.updateErrors > 0) {
    add(findings, "WARN", "autoupdate.update_errors", `auto-update.log shows ${input.updateErrors} update error line(s)`);
  }
  addBound(findings, input.autoUpdateStateFailures, 1, 3, "autoupdate.state_failures", () => `auto-update.json reports ${input.autoUpdateStateFailures} failure(s)`);
  if (input.worktreePreview.exists && !input.worktreePreview.valid) {
    add(findings, "WARN", "autoupdate.worktree_preview_invalid", "worktree-cleanup-preview.json exists but could not be parsed");
  } else if (input.worktreePreview.stuckCount > 0) {
    const ageMs = input.worktreePreview.oldestStuckStartedAtMs !== null ? Math.max(0, input.nowMs - input.worktreePreview.oldestStuckStartedAtMs) : 0;
    const ageHours = (ageMs / HOUR_MS).toFixed(1);
    if (ageMs > DAY_MS) add(findings, "FAIL", "autoupdate.worktree_preview_stuck", `${input.worktreePreview.stuckCount} worktree cleanup preview(s) stuck at seenAt=null for ${ageHours}h (> 24h)`);
    else add(findings, "WARN", "autoupdate.worktree_preview_stuck", `${input.worktreePreview.stuckCount} worktree cleanup preview(s) awaiting seenAt (${ageHours}h)`);
  }
  return { id: "autoUpdate", title: "Auto-Update & Drift", status: deriveStatus(findings), findings, metrics: input };
}

// ---------- Strictly Read-Only Collectors ----------

function safeExec(cmd: string, args: readonly string[], timeout = 2000, maxBuffer = 2 * MIB): string | null {
  try {
    return execFileSync(cmd, [...args], { encoding: "utf8", timeout, maxBuffer, stdio: ["ignore", "pipe", "ignore"], windowsHide: true });
  } catch {
    return null;
  }
}

function safeDirBytes(dirPath: string, maxDepth = 12): number {
  if (maxDepth < 0 || !existsSync(dirPath)) return 0;
  let total = 0;
  let entries;
  try { entries = readdirSync(dirPath, { withFileTypes: true }); } catch { return 0; }
  for (const entry of entries) {
    if (entry.isSymbolicLink()) continue;
    const full = join(dirPath, entry.name);
    if (entry.isDirectory()) total += safeDirBytes(full, maxDepth - 1);
    else if (entry.isFile()) { try { total += lstatSync(full).size; } catch { /* vanished */ } }
  }
  return total;
}

function readTailUtf8(filePath: string, maxBytes = MAX_LOG_TAIL_BYTES): string {
  if (!existsSync(filePath)) return "";
  let fd = -1;
  try {
    const st = statSync(filePath);
    if (!st.isFile() || st.size === 0) return "";
    const start = Math.max(0, st.size - maxBytes);
    const len = st.size - start;
    fd = openSync(filePath, "r");
    const buf = Buffer.allocUnsafe(len);
    const text = buf.subarray(0, readSync(fd, buf, 0, len, start)).toString("utf8");
    return start > 0 ? text.slice(text.indexOf("\n") + 1) : text;
  } catch {
    return "";
  } finally {
    if (fd >= 0) { try { closeSync(fd); } catch { /* ignore */ } }
  }
}

function readRotatedTail(basePath: string): string {
  return `${readTailUtf8(`${basePath}.1`)}\n${readTailUtf8(basePath)}`;
}

function readFileFreshness(filePath: string): FileFreshness {
  try {
    const st = statSync(filePath);
    return st.isFile() ? { exists: true, bytes: st.size, mtimeMs: st.mtimeMs } : { exists: false, bytes: 0, mtimeMs: null };
  } catch {
    return { exists: false, bytes: 0, mtimeMs: null };
  }
}

function readJsonRecord(filePath: string): Record<string, unknown> | null {
  if (!existsSync(filePath)) return null;
  try { return parseJsonObject(readFileSync(filePath, "utf8")); } catch { return null; }
}

function inspectSqliteDb(homeDir: string, name: string, cliAvailable: boolean): SqliteDbAudit {
  const dbPath = join(homeDir, name);
  const st = readFileFreshness(dbPath);
  const skipped = (exists: boolean, bytes: number, note: string): SqliteDbAudit => ({
    name, exists, bytes, status: "SKIPPED", autoVacuum: null, pageCount: null,
    freelistCount: null, pageSize: null, freelistRatio: null, reclaimableBytes: null, note,
  });
  if (!st.exists) return skipped(false, 0, "file not present");
  if (!cliAvailable) return skipped(true, st.bytes, "sqlite3 CLI unavailable");
  const out = safeExec("sqlite3", ["-readonly", toReadonlySqliteUri(dbPath), "PRAGMA auto_vacuum; PRAGMA page_count; PRAGMA freelist_count; PRAGMA page_size;"], 3000);
  return out === null ? skipped(true, st.bytes, "readonly pragma query failed or db busy") : parseSqlitePragmaOutput(name, st.bytes, out);
}

function collectCrashDumps(homeDir: string): { count: number; bytes: number } {
  const pendingDir = join(homeDir, "crashes", "pending");
  if (!existsSync(pendingDir)) return { count: 0, bytes: 0 };
  let count = 0, bytes = 0;
  try {
    for (const entry of readdirSync(pendingDir, { withFileTypes: true })) {
      if (!entry.isFile() || !entry.name.endsWith(".dmp")) continue;
      count++;
      try { bytes += lstatSync(join(pendingDir, entry.name)).size; } catch { /* race */ }
    }
  } catch { /* ignore */ }
  return { count, bytes };
}

function collectEpisodicLayout(homeDir: string): EpisodicLayoutSummary {
  const episodicDir = join(homeDir, "memory", "episodic");
  if (!existsSync(episodicDir)) return { exists: false, dateDirCount: 0, mdShardCount: 0, legacyJsonlCount: 0, malformedEntryCount: 0 };
  let dateDirCount = 0, mdShardCount = 0, legacyJsonlCount = 0, malformedEntryCount = 0;
  try {
    for (const entry of readdirSync(episodicDir, { withFileTypes: true })) {
      if (!entry.isDirectory() || !/^\d{4}-\d{2}-\d{2}$/.test(entry.name)) { malformedEntryCount++; continue; }
      dateDirCount++;
      for (const shard of readdirSync(join(episodicDir, entry.name), { withFileTypes: true })) {
        if (!shard.isFile()) malformedEntryCount++;
        else if (shard.name.endsWith(".md")) mdShardCount++;
        else if (shard.name.endsWith(".jsonl")) legacyJsonlCount++;
        else malformedEntryCount++;
      }
    }
  } catch { /* ignore */ }
  return { exists: true, dateDirCount, mdShardCount, legacyJsonlCount, malformedEntryCount };
}

function inspectProcessDetails(pid: number): { fdCount: number | null; nofileSoft: number | null; threadCount: number | null } {
  if (process.platform === "linux") {
    let fdCount: number | null = null, nofileSoft: number | null = null, threadCount: number | null = null;
    try { fdCount = readdirSync(`/proc/${pid}/fd`).length; } catch { /* exited */ }
    try { nofileSoft = parseProcLimitsNofileSoft(readFileSync(`/proc/${pid}/limits`, "utf8")); } catch { /* exited */ }
    try { threadCount = parseProcStatusThreads(readFileSync(`/proc/${pid}/status`, "utf8")); } catch { /* exited */ }
    return { fdCount, nofileSoft, threadCount };
  }
  if (process.platform === "darwin") {
    const lsofOut = safeExec("lsof", ["-n", "-P", "-p", String(pid), "-Fn"]);
    const psThreads = safeExec("ps", ["-M", "-p", String(pid)]);
    return {
      fdCount: lsofOut !== null ? parseLsofFdCount(lsofOut) : null,
      nofileSoft: null,
      threadCount: psThreads !== null ? Math.max(0, psThreads.split("\n").filter((l) => l.trim().length > 0).length - 1) : null,
    };
  }
  return { fdCount: null, nofileSoft: null, threadCount: null };
}

function collectLiveProcesses(): readonly ProcessSample[] {
  const out = safeExec("ps", ["-eo", "pid=,ppid=,pcpu=,rss=,args="], 3000, 8 * MIB);
  if (out === null) return [];
  return parsePsOutput(out, process.pid).map((p) =>
    p.role === "goat2-host" || p.role === "goat2-pen"
      ? { ...p, ...inspectProcessDetails(p.pid) }
      : { ...p, fdCount: null, nofileSoft: null, threadCount: null },
  );
}

function scanLevelDbForCardsV2(levelDbDir: string): { bytes: number; hasCardsV2: boolean; hasCardsV2Refused: boolean } {
  if (!existsSync(levelDbDir)) return { bytes: 0, hasCardsV2: false, hasCardsV2Refused: false };
  const bytes = safeDirBytes(levelDbDir, 3);
  let hasCardsV2 = false, hasCardsV2Refused = false;
  try {
    for (const entry of readdirSync(levelDbDir, { withFileTypes: true })) {
      if (!entry.isFile() || (!entry.name.endsWith(".ldb") && !entry.name.endsWith(".log"))) continue;
      const tail = readTailUtf8(join(levelDbDir, entry.name), MIB);
      if (tail.includes("goat2.cards.v2")) hasCardsV2 = true;
      if (/goat2\.cards\.v2\.[0-9a-f]+\.refused/.test(tail)) hasCardsV2Refused = true;
    }
  } catch { /* ignore */ }
  return { bytes, hasCardsV2, hasCardsV2Refused };
}

function collectInstalledVersions(installPrefix: string, homeDir: string): { versions: string[]; stableCurrentVersion: string | null } {
  const versionsDir = existsSync(join(installPrefix, "versions")) ? join(installPrefix, "versions") : join(homeDir, "versions");
  const versions: string[] = [];
  try {
    if (existsSync(versionsDir)) {
      for (const e of readdirSync(versionsDir, { withFileTypes: true })) if (e.isDirectory() && !e.name.startsWith(".")) versions.push(e.name);
    }
  } catch { /* ignore */ }
  let stableCurrentVersion: string | null = null;
  const currentDir = join(installPrefix, "current");
  try {
    if (existsSync(currentDir)) {
      for (const e of readdirSync(currentDir, { withFileTypes: true })) {
        if (!e.isDirectory()) continue;
        const verFile = join(currentDir, e.name, ".goat2-version");
        if (existsSync(verFile)) { stableCurrentVersion = readFileSync(verFile, "utf8").trim() || null; break; }
      }
    }
  } catch { /* ignore */ }
  return { versions, stableCurrentVersion };
}

export function runFleetAudit(options: RunAuditOptions): FleetAuditReport {
  const started = performance.now(), nowMs = options.nowMs ?? Date.now();
  const homeDir = resolve(options.homeDir), installPrefix = resolve(options.installPrefix);
  const procs = options.skipLiveProcs ? [] : collectLiveProcesses();
  const byRole = (role: ProcessRole) => procs.filter((p) => p.role === role);

  const dirBytes: Record<string, number> = {};
  for (const rel of ["providers/antigravity", "threads", "worktrees", "desktop", "desktop/Cache", "cache/repo-map"]) {
    dirBytes[rel] = safeDirBytes(join(homeDir, rel));
  }
  const crashes = collectCrashDumps(homeDir);
  const sqliteCliAvailable = safeExec("sqlite3", ["--version"]) !== null;
  const sqliteDbs = ["remote_cards.sqlite", "search.sqlite", "usage-ledger-cursor.sqlite3", "hub-transfer.sqlite"].map(
    (name) => inspectSqliteDb(homeDir, name, sqliteCliAvailable),
  );
  const usageJson = readFileFreshness(join(homeDir, "usage-ledger-cursor.json"));
  const storageCheck = evaluateStorage({
    dirBytes, crashDumpCount: crashes.count, crashDumpBytes: crashes.bytes, sqliteDbs, sqliteCliAvailable,
    staleUsageLedgerJsonBytes: usageJson.exists ? usageJson.bytes : null,
    hasUsageLedgerSqlite: sqliteDbs.some((d) => d.name === "usage-ledger-cursor.sqlite3" && d.exists),
  });

  const hostLogCounts = parseHostJsonl(readRotatedTail(join(homeDir, "logs", "host.jsonl")), nowMs);
  const daemonCounts = parseDaemonLog(readRotatedTail(join(homeDir, "pen", "daemon.log")), nowMs);
  const pushRelayPath = join(homeDir, "push-relay.json");
  const pushRelayPresent = existsSync(pushRelayPath);
  const pushRelayRec = pushRelayPresent ? readJsonRecord(pushRelayPath) : null;
  const penCheck = evaluatePenConnectivity({
    penProcesses: byRole("goat2-pen"), daemonEmfileCount: daemonCounts.emfileCount, daemonStormCount: daemonCounts.stormCount,
    pushRelayPresent, pushRelayValid: pushRelayRec !== null,
    pushRelayHasBaseUrl: typeof pushRelayRec?.baseUrl === "string" && pushRelayRec.baseUrl.trim().length > 0,
    pushRelaySealV1Enabled: pushRelayRec ? (typeof pushRelayRec.sealV1Enabled === "boolean" ? pushRelayRec.sealV1Enabled : true) : null,
    hostLog503Count: hostLogCounts.count503, hostLog4408Count: hostLogCounts.count4408,
    hostLog4429Count: hostLogCounts.count4429, hostLog4430Count: hostLogCounts.count4430, helloRefusalCount: hostLogCounts.helloRefusals,
  });

  const settingsPath = join(homeDir, "settings.json");
  const settingsRoot = readJsonRecord(settingsPath);
  const settingsObj = settingsRoot?.settings && typeof settingsRoot.settings === "object" ? (settingsRoot.settings as Record<string, unknown>) : settingsRoot;
  const pendingPath = join(homeDir, "memory", ".dream", "pending_l1_approval.json");
  const pendingFresh = readFileFreshness(pendingPath);
  const memoryCheck = evaluateMemoryDreaming({
    nowMs, settingsPresent: existsSync(settingsPath),
    memoryEnabled: typeof settingsObj?.memoryEnabled === "boolean" ? settingsObj.memoryEnabled : null,
    memoryDreamEnabled: typeof settingsObj?.memoryDreamEnabled === "boolean" ? settingsObj.memoryDreamEnabled : null,
    memoryDreamRequireL1Approval: typeof settingsObj?.memoryDreamRequireL1Approval === "boolean" ? settingsObj.memoryDreamRequireL1Approval : null,
    pendingL1: pendingFresh.exists ? parsePendingL1Approval(readTailUtf8(pendingPath, 512 * KIB), pendingFresh.mtimeMs) : { exists: false, valid: true, itemCount: 0, oldestAtMs: null },
    memoryMd: readFileFreshness(join(homeDir, "memory", "MEMORY.md")),
    userMd: readFileFreshness(join(homeDir, "memory", "USER.md")),
    episodic: collectEpisodicLayout(homeDir),
  });

  const cpuCheck = evaluateCpuAndStalls({ processes: procs, stalls24h: parseStallsNdjson(readRotatedTail(join(homeDir, "logs", "stalls.ndjson")), nowMs) });
  const mainProcesses = byRole("electron-main");
  const levelDb = scanLevelDbForCardsV2(join(homeDir, "desktop", "Local Storage", "leveldb"));
  const desktopCounts = parseDesktopLog(readRotatedTail(join(homeDir, "logs", "desktop.log")), nowMs);
  const electronCheck = evaluateElectronRenderer({
    desktopDirExists: existsSync(join(homeDir, "desktop")), mainProcesses,
    rendererProcesses: byRole("electron-renderer"), gpuProcesses: byRole("electron-gpu"),
    orphanedCrashpadCount: byRole("chrome_crashpad_handler").filter((p) => p.ppid === 1 || mainProcesses.length === 0).length,
    localStorageBytes: levelDb.bytes, hasCardsV2: levelDb.hasCardsV2, hasCardsV2Refused: levelDb.hasCardsV2Refused,
    watchdogRenderersZero24h: desktopCounts.watchdogRenderersZero, childProcessGone24h: desktopCounts.childProcessGone,
  });

  const plainCounts = parsePlainHostLog(`${readTailUtf8(join(homeDir, "logs", "host.log"))}\n${readTailUtf8(join(homeDir, "service.log"))}`, nowMs);
  const hostCheck = evaluateHostHealth({
    hostProcesses: byRole("goat2-host"), embedWorkers: byRole("memory-embed-worker"),
    panicCount24h: hostLogCounts.panics + plainCounts.panics, sqliteBusyCount24h: hostLogCounts.sqliteBusy + plainCounts.sqliteBusy,
    openraftWarnCount24h: hostLogCounts.openraftWarns + plainCounts.openraftWarns, leakedActivateShellCount: byRole("goat2-activate").length,
  });

  // Reads only host.json.version; never reads token or screenRelayCredential.
  const hostJsonRec = readJsonRecord(join(homeDir, "host.json"));
  const runningVersion = typeof hostJsonRec?.version === "string" && hostJsonRec.version.trim().length > 0 ? hostJsonRec.version.trim() : null;
  const { versions: installedVersions, stableCurrentVersion } = collectInstalledVersions(installPrefix, homeDir);
  const autoUpdateCounts = parseAutoUpdateLog(readTailUtf8(join(homeDir, "auto-update.log")), nowMs);
  const autoUpdateStateRec = readJsonRecord(join(homeDir, "auto-update.json"));
  const previewPath = join(homeDir, "worktree-cleanup-preview.json");
  const autoUpdateCheck = evaluateAutoUpdateDrift({
    nowMs, runningVersion, installedVersions, stableCurrentVersion,
    updateRollbackFailures: autoUpdateCounts.rollbackFailures, updateRestartSecRefusals: autoUpdateCounts.restartSecRefusals,
    updateErrors: autoUpdateCounts.updateErrors, autoUpdateStateFailures: parseAutoUpdateFailures(autoUpdateStateRec?.failures),
    worktreePreview: existsSync(previewPath) ? parseWorktreeCleanupPreview(readTailUtf8(previewPath, 512 * KIB)) : { exists: false, valid: true, stuckCount: 0, oldestStuckStartedAtMs: null },
  });

  const allChecks = [storageCheck, penCheck, memoryCheck, cpuCheck, electronCheck, hostCheck, autoUpdateCheck] as const;
  let overall: AuditStatus = "PASS", pass = 0, warn = 0, fail = 0;
  for (const c of allChecks) { overall = maxStatus(overall, c.status); if (c.status === "PASS") pass++; else if (c.status === "WARN") warn++; else fail++; }
  return {
    schemaVersion: 1, auditedAt: new Date(nowMs).toISOString(), host: hostname(),
    platform: process.platform, arch: process.arch, homeDir, durationMs: Math.round(performance.now() - started), overall,
    counts: { pass, warn, fail, skipped: storageCheck.metrics.sqliteDbs.filter((d) => d.status === "SKIPPED").length },
    checks: { storage: storageCheck, pen: penCheck, memory: memoryCheck, cpuAndStalls: cpuCheck, electron: electronCheck, host: hostCheck, autoUpdate: autoUpdateCheck },
  };
}

export function formatHumanReport(report: FleetAuditReport): string {
  const lines = [
    `GOAT 2 Fleet Audit [${report.overall}] host=${report.host} (${report.platform}/${report.arch}) duration=${report.durationMs}ms`,
    `home=${report.homeDir} auditedAt=${report.auditedAt}`,
    `summary: ${report.counts.pass} PASS, ${report.counts.warn} WARN, ${report.counts.fail} FAIL (${report.counts.skipped} sqlite sub-checks skipped)`,
    "",
  ];
  const ordered = [report.checks.storage, report.checks.pen, report.checks.memory, report.checks.cpuAndStalls, report.checks.electron, report.checks.host, report.checks.autoUpdate];
  ordered.forEach((check, i) => {
    lines.push(`${i + 1}. [${check.status}] ${check.title}`);
    if (check.findings.length === 0) lines.push("   - No issues detected.");
    else for (const f of check.findings) lines.push(`   - [${f.severity}] (${f.code}) ${redactText(f.message)}`);
  });
  return lines.join("\n");
}

function parseCliArgs(argv: readonly string[]) {
  let json = false, skipLiveProcs = false, failOnError = false, help = false;
  let explicitHome: string | null = null, explicitInstallPrefix: string | null = null;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--json") json = true;
    else if (arg === "--no-live-procs") skipLiveProcs = true;
    else if (arg === "--fail-on-error") failOnError = true;
    else if (arg === "--help" || arg === "-h") help = true;
    else if (arg === "--home" || arg === "--install-prefix") {
      const next = argv[++i];
      if (!next) throw new Error(`${arg} requires a directory path`);
      if (arg === "--home") explicitHome = next; else explicitInstallPrefix = next;
    } else throw new Error(`unknown argument: ${String(arg)}`);
  }
  const homeDir = explicitHome ?? (process.env.GOAT2_DATA_DIR || process.env.GOAT2_HOME || join(homedir(), ".goat2"));
  const installPrefix = explicitInstallPrefix ?? (skipLiveProcs && explicitHome ? join(homeDir, ".local-install") : join(homedir(), ".local", "share", "goat2-host"));
  return { json, homeDir, installPrefix, skipLiveProcs, failOnError, help };
}

function main(): void {
  let opts;
  try { opts = parseCliArgs(process.argv.slice(2)); } catch (err) {
    console.error(`goat2-fleet-audit: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(2);
  }
  if (opts.help) { console.log("Usage: node scripts/goat2-fleet-audit.ts [--json] [--home <dir>] [--install-prefix <dir>] [--no-live-procs] [--fail-on-error]"); return; }
  const report = runFleetAudit({ homeDir: opts.homeDir, installPrefix: opts.installPrefix, skipLiveProcs: opts.skipLiveProcs });
  console.log(opts.json ? JSON.stringify(report, null, 2) : formatHumanReport(report));
  if (opts.failOnError && report.overall === "FAIL") process.exitCode = 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();

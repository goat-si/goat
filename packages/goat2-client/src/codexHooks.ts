import type {
  CodexHookMetadata,
  CodexHookSource,
  CodexHookStateUpdate,
  CodexHooksListEntry,
  CodexHooksRequest,
  CodexHooksResult,
  MachineRef,
} from "@goat2/contracts-rs";

/** Mirrors `codex-rs` and ChatGPT Desktop `HookReviewDialog`: non-managed hooks that are untrusted or modified need person review. */
export function codexHookNeedsReview(hook: CodexHookMetadata): boolean {
  return !hook.isManaged && (hook.trustStatus === "untrusted" || hook.trustStatus === "modified");
}

/** Composer banner trigger matching ChatGPT Desktop `154206`: only enabled hooks needing review prompt in a thread. */
export function codexHookNeedsBanner(hook: CodexHookMetadata): boolean {
  return hook.enabled && codexHookNeedsReview(hook);
}

/** Collects every hook across entries, sorted deterministically by displayOrder then hookId. */
export function flattenCodexHooks(entries: ReadonlyArray<CodexHooksListEntry>): ReadonlyArray<CodexHookMetadata> {
  const seen = new Set<string>();
  const out: CodexHookMetadata[] = [];
  for (const entry of entries) {
    for (const hook of entry.hooks) {
      if (seen.has(hook.hookId)) continue;
      seen.add(hook.hookId);
      out.push(hook);
    }
  }
  return out;
}

/** Collects hooks that need person approval (either for the banner or settings "Trust all"). */
export function hooksNeedingReview(
  entries: ReadonlyArray<CodexHooksListEntry>,
  options?: { readonly enabledOnly?: boolean },
): ReadonlyArray<CodexHookMetadata> {
  const pred = options?.enabledOnly ? codexHookNeedsBanner : codexHookNeedsReview;
  return flattenCodexHooks(entries).filter(pred);
}

/**
 * Builds the atomic "Trust all" (`전체 승인`) update batch for every non-managed untrusted or modified hook
 * in the exact snapshot the person reviewed. Each entry pins `trustedHash = hook.currentHash` so any on-disk
 * modification between review and approval triggers a safe `conflict` response instead of approving unseen code.
 * Managed hooks (`isManaged === true`) are always excluded because Codex rejects writes to managed requirements.
 */
export function buildTrustAllUpdates(hooks: ReadonlyArray<CodexHookMetadata>): ReadonlyArray<CodexHookStateUpdate> {
  const updates: CodexHookStateUpdate[] = [];
  const seen = new Set<string>();
  for (const hook of hooks) {
    if (!codexHookNeedsReview(hook)) continue;
    if (seen.has(hook.hookId)) continue;
    seen.add(hook.hookId);
    updates.push({
      hookId: hook.hookId,
      trustedHash: hook.currentHash,
    });
  }
  return updates;
}

/** Builds an atomic trust update batch for a selected subset of hooks from the reviewed snapshot. */
export function buildSelectedTrustUpdates(
  hooks: ReadonlyArray<CodexHookMetadata>,
  selectedHookIds: ReadonlySet<string>,
): ReadonlyArray<CodexHookStateUpdate> {
  const updates: CodexHookStateUpdate[] = [];
  const seen = new Set<string>();
  for (const hook of hooks) {
    if (!selectedHookIds.has(hook.hookId)) continue;
    if (!codexHookNeedsReview(hook)) continue;
    if (seen.has(hook.hookId)) continue;
    seen.add(hook.hookId);
    updates.push({
      hookId: hook.hookId,
      trustedHash: hook.currentHash,
    });
  }
  return updates;
}

/** Builds a single-hook enable/disable update (never allowed for managed hooks). */
export function buildToggleEnabledUpdate(
  hook: CodexHookMetadata,
  enabled: boolean,
): CodexHookStateUpdate | null {
  if (hook.isManaged) return null;
  return {
    hookId: hook.hookId,
    enabled,
  };
}

/**
 * Deterministic fingerprint of the pending-review hook set so session-level "Not now" dismissals
 * automatically re-open if a hook is added or modified on disk.
 */
export function codexHooksSnapshotSignature(hooks: ReadonlyArray<CodexHookMetadata>): string {
  const parts = hooks
    .filter(codexHookNeedsBanner)
    .map((h) => `${h.hookId}:${h.currentHash}:${h.trustStatus}`)
    .sort();
  return parts.join("|");
}

export type CodexHookSourceGroupKey = "projects" | "config" | "plugins" | "other";

export function codexHookSourceGroup(source: CodexHookSource): CodexHookSourceGroupKey {
  switch (source) {
    case "project":
      return "projects";
    case "user":
    case "system":
    case "sessionFlags":
    case "mdm":
    case "cloudRequirements":
    case "cloudManagedConfig":
    case "legacyManagedConfigFile":
    case "legacyManagedConfigMdm":
      return "config";
    case "plugin":
      return "plugins";
    default:
      return "other";
  }
}

export interface CodexHooksGroupedBySource {
  readonly projects: ReadonlyArray<CodexHookMetadata>;
  readonly config: ReadonlyArray<CodexHookMetadata>;
  readonly plugins: ReadonlyArray<CodexHookMetadata>;
  readonly other: ReadonlyArray<CodexHookMetadata>;
}

/** Groups hooks into ChatGPT Desktop's source buckets (Projects / Config / Plugins / Other). */
export function groupCodexHooksBySource(
  entries: ReadonlyArray<CodexHooksListEntry>,
): CodexHooksGroupedBySource {
  const projects: CodexHookMetadata[] = [];
  const config: CodexHookMetadata[] = [];
  const plugins: CodexHookMetadata[] = [];
  const other: CodexHookMetadata[] = [];
  for (const hook of flattenCodexHooks(entries)) {
    const bucket = codexHookSourceGroup(hook.source);
    if (bucket === "projects") projects.push(hook);
    else if (bucket === "config") config.push(hook);
    else if (bucket === "plugins") plugins.push(hook);
    else other.push(hook);
  }
  return { projects, config, plugins, other };
}

export interface CodexHookSourceCounts {
  readonly total: number;
  readonly projects: number;
  readonly config: number;
  readonly plugins: number;
  readonly other: number;
  readonly modifiedCount: number;
  readonly untrustedCount: number;
}

/** Counts hooks by source group and trust state for the banner summary before one-click Trust all. */
export function summarizeCodexHooks(hooks: ReadonlyArray<CodexHookMetadata>): CodexHookSourceCounts {
  let projects = 0;
  let config = 0;
  let plugins = 0;
  let other = 0;
  let modifiedCount = 0;
  let untrustedCount = 0;
  for (const hook of hooks) {
    const group = codexHookSourceGroup(hook.source);
    if (group === "projects") projects += 1;
    else if (group === "config") config += 1;
    else if (group === "plugins") plugins += 1;
    else other += 1;
    if (hook.trustStatus === "modified") modifiedCount += 1;
    else if (hook.trustStatus === "untrusted") untrustedCount += 1;
  }
  return {
    total: hooks.length,
    projects,
    config,
    plugins,
    other,
    modifiedCount,
    untrustedCount,
  };
}

/** Verbatim one-line handler string (full command or MCP tool) for Details, Copy, and security approval surfaces. */
export function codexHookHandlerSummary(hook: CodexHookMetadata): string {
  switch (hook.handlerType) {
    case "command":
      return hook.command;
    case "mcpTool":
      return `${hook.server}.${hook.tool}`;
    case "prompt":
      return "prompt";
    case "agent":
      return "agent";
  }
}

const SCRIPT_RUNNERS = new Set([
  "node",
  "bun",
  "deno",
  "tsx",
  "ts-node",
  "python",
  "python3",
  "bash",
  "sh",
  "zsh",
  "ruby",
  "perl",
  "pwsh",
  "powershell",
]);

const SCRIPT_EXTENSION_RE = /\.(?:mjs|cjs|js|ts|mts|cts|py|sh|bash|zsh|rb|pl|ps1)$/i;

const GENERIC_SCRIPT_STEMS = new Set([
  "index",
  "main",
  "cli",
  "run",
  "hook",
  "hooks",
  "start",
  "entry",
  "app",
  "server",
  "script",
]);

const GENERIC_PARENT_DIRS = new Set([
  "dist",
  "build",
  "bin",
  "scripts",
  "hooks",
  "src",
  "lib",
  "out",
  "esm",
  "cjs",
]);

function normalizeIdent(value: string): string {
  return value.toLowerCase().replace(/[^a-z0-9]/g, "");
}

function normalizePathKey(path: string): string {
  return path.trim().replace(/\\/g, "/");
}

const SAFE_NO_ARG_RUNNER_FLAGS: Readonly<Record<string, ReadonlySet<string>>> = {
  node: new Set([
    "--no-warnings",
    "--no-deprecation",
    "--trace-warnings",
    "--enable-source-maps",
    "--experimental-strip-types",
    "--experimental-transform-types",
    "--experimental-vm-modules",
    "--experimental-modules",
    "--no-experimental-strip-types",
    "--preserve-symlinks",
    "--preserve-symlinks-main",
    "--unhandled-rejections=strict",
    "--unhandled-rejections=warn",
  ]),
  bun: new Set(["--hot", "--watch", "--smol", "--no-install", "--bun"]),
  deno: new Set(["--allow-all", "--allow-read", "--allow-write", "--allow-env", "--allow-run", "--no-check", "--quiet", "-A", "-q"]),
  tsx: new Set(["--no-cache"]),
  "ts-node": new Set(["--transpile-only", "-T", "--esm"]),
  python: new Set(["-u", "-B", "-s", "-S", "-E", "-I", "-O", "-OO", "-q", "-v"]),
  python3: new Set(["-u", "-B", "-s", "-S", "-E", "-I", "-O", "-OO", "-q", "-v"]),
  bash: new Set(["-e", "-u", "-x", "-o", "--noprofile", "--norc", "--posix"]),
  sh: new Set(["-e", "-u", "-x"]),
  zsh: new Set(["-e", "-u", "-x", "-f", "--no-rcs"]),
  ruby: new Set(["-w", "-W0", "-W1", "-W2", "--disable-gems"]),
  perl: new Set(["-w", "-W", "-T", "-t"]),
  pwsh: new Set(["-NoProfile", "-NonInteractive", "-NoLogo", "-noprofile", "-noninteractive", "-nologo"]),
  powershell: new Set(["-NoProfile", "-NonInteractive", "-NoLogo", "-noprofile", "-noninteractive", "-nologo"]),
};

function isSafeNoArgRunnerFlag(flag: string, runnerBase: string): boolean {
  const allowed = SAFE_NO_ARG_RUNNER_FLAGS[runnerBase];
  if (!allowed) return false;
  if (runnerBase === "bash" && flag === "-o") return false;
  return allowed.has(flag) || allowed.has(flag.toLowerCase());
}

function tokenizeSimpleShellCommand(command: string): string[] | null {
  if (/[\r\n]/.test(command)) return null;
  const tokens: string[] = [];
  const chars: string[] = [];
  let inSingle = false;
  let inDouble = false;
  let hasToken = false;
  for (let i = 0; i < command.length; i += 1) {
    const ch = command.charAt(i);
    const prev = i > 0 ? command.charAt(i - 1) : " ";
    const next = i + 1 < command.length ? command.charAt(i + 1) : "";
    if (inSingle) {
      if (ch === "'") inSingle = false;
      else chars.push(ch);
      continue;
    }
    if (inDouble) {
      if (ch === "\\" && next !== "") {
        if (next === '"' || next === "\\" || next === "$" || next === "`") {
          chars.push(next);
          i += 1;
        } else {
          chars.push(ch);
        }
      } else if (ch === '"') {
        inDouble = false;
      } else if (ch === "`" || (ch === "$" && next === "(")) {
        return null;
      } else {
        chars.push(ch);
      }
      continue;
    }
    if (ch === "'") {
      inSingle = true;
      hasToken = true;
      continue;
    }
    if (ch === '"') {
      inDouble = true;
      hasToken = true;
      continue;
    }
    // Preserve unquoted Windows path separators (`C:\Hooks\demo.mjs`), only treating `\` as escape before whitespace/quotes/shell chars.
    if (ch === "\\" && next !== "") {
      if (/[\s"'\\|;&><`$#]/.test(next)) {
        chars.push(next);
        hasToken = true;
        i += 1;
        continue;
      }
      chars.push(ch);
      hasToken = true;
      continue;
    }
    // Reject shell comments, pipes, chains, redirections, and command substitutions.
    if (
      (ch === "#" && /\s/.test(prev)) ||
      ch === "|" ||
      ch === ";" ||
      ch === "&" ||
      ch === ">" ||
      ch === "<" ||
      ch === "`" ||
      (ch === "$" && next === "(")
    ) {
      return null;
    }
    if (/\s/.test(ch)) {
      if (hasToken) {
        tokens.push(chars.join(""));
        chars.length = 0;
        hasToken = false;
      }
      continue;
    }
    chars.push(ch);
    hasToken = true;
  }
  if (inSingle || inDouble) return null;
  if (hasToken) tokens.push(chars.join(""));
  return tokens;
}

function basenameOf(rawPath: string): string {
  const parts = rawPath.split(/[\\/]/).filter(Boolean);
  return parts.at(-1) ?? rawPath;
}

function extractScriptCompactLabel(
  scriptPath: string,
  pluginId: string | null | undefined,
  eventName: string,
): string {
  const segments = scriptPath.split(/[\\/]/).filter(Boolean);
  const rawBase = segments.at(-1) ?? scriptPath;
  const stem = rawBase.replace(SCRIPT_EXTENSION_RE, "") || rawBase;
  const cleanPlugin = pluginId?.trim() || "";
  const normStem = normalizeIdent(stem);
  const normEvent = normalizeIdent(eventName);
  const isGenericStem = GENERIC_SCRIPT_STEMS.has(stem.toLowerCase());

  if (cleanPlugin) {
    if (isGenericStem || (normEvent.length > 0 && normStem === normEvent)) {
      return cleanPlugin;
    }
    const normPlugin = normalizeIdent(cleanPlugin);
    if (normPlugin.length > 0 && normStem.includes(normPlugin)) {
      return stem;
    }
    return `${cleanPlugin}/${stem}`;
  }

  if (isGenericStem) {
    for (let i = segments.length - 2; i >= 0; i -= 1) {
      const candidate = segments[i];
      if (candidate && !GENERIC_PARENT_DIRS.has(candidate.toLowerCase()) && !candidate.endsWith(":")) {
        return stem.toLowerCase() === "index" || stem.toLowerCase() === "main"
          ? candidate
          : `${candidate}/${stem}`;
      }
    }
  }
  return stem;
}

/**
 * Short, human-readable summary label for compact trusted/managed hook rows so UI never dumps
 * 140-char raw node CLI paths into summary rows. Security approval surfaces must ALWAYS render
 * the verbatim `codexHookHandlerSummary(hook)` alongside or instead of this label.
 */
export function codexHookCompactSummary(hook: CodexHookMetadata): string {
  if (hook.handlerType !== "command") {
    return codexHookHandlerSummary(hook);
  }
  const raw = hook.command;
  const trimmed = raw.trim();
  if (!trimmed) {
    return "command";
  }
  if (trimmed.startsWith("#")) return trimmed;

  const tokens = tokenizeSimpleShellCommand(trimmed);
  if (!tokens || tokens.length === 0) return trimmed;

  let idx = 0;
  // Unwrap leading `env` / `/usr/bin/env` and `KEY=VALUE` assignments.
  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok === undefined) break;
    const base = basenameOf(tok).toLowerCase().replace(/\.(?:exe|cmd)$/i, "");
    if (base === "env") {
      idx += 1;
      while (idx < tokens.length) {
        const flag = tokens[idx];
        if (!flag || !flag.startsWith("-")) break;
        if (flag === "-i" || flag === "-0" || flag === "--ignore-environment") {
          idx += 1;
          continue;
        }
        if (flag === "-u" && idx + 1 < tokens.length) {
          idx += 2;
          continue;
        }
        return trimmed;
      }
      continue;
    }
    if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(tok)) {
      idx += 1;
      continue;
    }
    break;
  }

  const first = tokens[idx];
  if (first === undefined) return trimmed;

  const firstBase = basenameOf(first).toLowerCase().replace(/\.(?:exe|cmd)$/i, "");

  if (SCRIPT_RUNNERS.has(firstBase)) {
    let scan = idx + 1;
    while (scan < tokens.length) {
      const flag = tokens[scan];
      if (!flag || !flag.startsWith("-")) break;
      if (flag === "--") {
        scan += 1;
        break;
      }
      // Strictly skip only known no-argument flags for this runner; any eval/option-taking/unknown flag falls back verbatim.
      if (!isSafeNoArgRunnerFlag(flag, firstBase)) return trimmed;
      scan += 1;
    }
    const scriptToken = tokens[scan];
    if (!scriptToken) return trimmed;
    if (/[\\/]/.test(scriptToken) || SCRIPT_EXTENSION_RE.test(scriptToken)) {
      const label = extractScriptCompactLabel(scriptToken, hook.pluginId, hook.eventName).trim();
      return label || trimmed;
    }
    return trimmed;
  }

  // Direct path execution (e.g. `/Users/.../scripts/notify-turn-complete.sh` or `scripts/notify.sh`).
  if (/[\\/]/.test(first)) {
    const label = extractScriptCompactLabel(first, hook.pluginId, hook.eventName).trim();
    return label || trimmed;
  }

  return trimmed;
}

/** True when any entry error matches this hook's `sourcePath`. */
export function codexHookHasSourceError(
  hook: CodexHookMetadata,
  entries: ReadonlyArray<CodexHooksListEntry>,
): boolean {
  const target = normalizePathKey(hook.sourcePath);
  if (!target) return false;
  for (const entry of entries) {
    for (const err of entry.errors) {
      const errPath = normalizePathKey(err.path);
      if (errPath && errPath === target) return true;
    }
  }
  return false;
}

/**
 * True when any error in `entries` maps to a plugin hook or cannot be confidently attributed to a
 * non-plugin hook, in which case the plugin group must stay expanded so errors are never hidden.
 */
export function codexHooksPluginGroupHasError(
  entries: ReadonlyArray<CodexHooksListEntry>,
): boolean {
  const nonPluginPaths = new Set<string>();
  const pluginPaths = new Set<string>();
  for (const entry of entries) {
    for (const hook of entry.hooks) {
      const key = normalizePathKey(hook.sourcePath);
      if (!key) continue;
      if (codexHookSourceGroup(hook.source) === "plugins") pluginPaths.add(key);
      else nonPluginPaths.add(key);
    }
  }
  for (const entry of entries) {
    if (entry.errors.length === 0) continue;
    for (const err of entry.errors) {
      const errPath = normalizePathKey(err.path);
      if (!errPath || pluginPaths.has(errPath) || !nonPluginPaths.has(errPath)) {
        return true;
      }
    }
  }
  return false;
}

export interface CodexHooksCommandScope {
  readonly instanceId?: string | null | undefined;
  readonly cwd?: string | null | undefined;
  readonly threadId?: string | null | undefined;
  readonly machine?: MachineRef | null | undefined;
}

export function buildCodexHooksListCommand(
  scope: CodexHooksCommandScope & { readonly forceRefresh?: boolean },
) {
  const request: CodexHooksRequest = {
    op: "list",
    ...(scope.instanceId ? { instanceId: scope.instanceId } : {}),
    ...(scope.cwd ? { cwd: scope.cwd } : {}),
    ...(scope.threadId ? { threadId: scope.threadId } : {}),
    ...(scope.forceRefresh ? { forceRefresh: true } : {}),
  };
  return {
    type: "codex_hooks" as const,
    request,
    ...(scope.machine ? { machine: scope.machine } : {}),
  };
}

export function buildCodexHooksUpdateCommand(
  scope: CodexHooksCommandScope,
  updates: ReadonlyArray<CodexHookStateUpdate>,
) {
  const request: CodexHooksRequest = {
    op: "update",
    ...(scope.instanceId ? { instanceId: scope.instanceId } : {}),
    ...(scope.cwd ? { cwd: scope.cwd } : {}),
    ...(scope.threadId ? { threadId: scope.threadId } : {}),
    updates: [...updates],
  };
  return {
    type: "codex_hooks" as const,
    request,
    ...(scope.machine ? { machine: scope.machine } : {}),
  };
}

/** Extracts a typed `CodexHooksResult` from a `CommandResult.value`. */
export function readCodexHooksResult(value: unknown): CodexHooksResult | null {
  if (!value || typeof value !== "object") return null;
  const candidate = (value as { codexHooks?: unknown }).codexHooks;
  if (!candidate || typeof candidate !== "object") return null;
  const rec = candidate as Partial<CodexHooksResult>;
  if (typeof rec.status !== "string" || !Array.isArray(rec.entries)) return null;
  return rec as CodexHooksResult;
}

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

/** Human-readable one-line summary of a hook's handler (command or MCP tool). */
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

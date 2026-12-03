// Shared GOAT screen-tool detection and scrubbed approval formatting for SDK helper engines
// (OpenCode 1.x, OpenCode 2.x, Muse). Mirrors the ACP/Claude/Pi contract: screen approvals always
// show prompt `"Screen tool"` and a scrubbed `reason` naming the verified GOAT tool and call id,
// never raw `code`, `invocationToken`, or arbitrary input payloads.

const MAX_LABEL_PART_CHARS = 120;
const MAX_DISPATCH_DEPTH = 8;

export function sanitizeApprovalPart(text: string): string {
  let clean = "";
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    clean += code < 0x20 || code === 0x7f ? " " : ch;
  }
  const trimmed = clean.trim();
  if (trimmed.length > MAX_LABEL_PART_CHARS) {
    return `${trimmed.slice(0, MAX_LABEL_PART_CHARS)}...`;
  }
  return trimmed;
}

/**
 * Extract the bare GOAT MCP tool name when `raw` names a tool on GOAT's server (bare `goat_*`,
 * `mcp__goat__<tool>`, `goat__<tool>`, `goat.<tool>`, `goat/<tool>`, `goat_goat_<tool>`,
 * `<goatServer>_<tool>`, or OpenCode 2's thread-scoped `goat-<id>_<tool>`).
 * Returns `undefined` for foreign MCP servers (e.g. `mcp__other__goat_screen_run`).
 */
export function extractGoatToolName(raw: string | undefined, goatServer?: string): string | undefined {
  if (typeof raw !== "string") return undefined;
  const trimmed = raw.trim();
  if (trimmed.length === 0) return undefined;
  const lower = trimmed.toLowerCase();

  if (goatServer !== undefined && goatServer.trim().length > 0) {
    const prefix = `${goatServer.trim().toLowerCase()}_`;
    if (lower.startsWith(prefix) && trimmed.length > prefix.length) {
      return trimmed.slice(prefix.length);
    }
  }

  for (const prefix of ["mcp__goat__", "goat__", "goat.", "goat/"] as const) {
    if (lower.startsWith(prefix) && trimmed.length > prefix.length) {
      return trimmed.slice(prefix.length);
    }
  }

  if (lower.startsWith("goat_goat_") && trimmed.length > "goat_".length) {
    return trimmed.slice("goat_".length);
  }

  const threadScoped = /^goat-[a-z0-9_-]+_(goat_[a-z0-9_]+)$/i.exec(trimmed);
  if (threadScoped?.[1]) {
    return threadScoped[1];
  }

  if (
    lower === "goat_screen_run" ||
    lower === "goat_call" ||
    lower === "goat_run" ||
    lower === "goat_code_run"
  ) {
    return lower;
  }

  return undefined;
}

/**
 * Resolve the target path of a `goat_call` / `surface.call` payload, unwrapping nested
 * `surface.call` / `goat_call` envelopes up to {@link MAX_DISPATCH_DEPTH}.
 */
export function extractGoatCallTarget(input: unknown, depth = 0): string | undefined {
  if (depth > MAX_DISPATCH_DEPTH || typeof input !== "object" || input === null || Array.isArray(input)) {
    return undefined;
  }
  const record = input as Record<string, unknown>;
  for (const key of ["path", "name", "tool"] as const) {
    const value = record[key];
    if (typeof value !== "string") continue;
    const trimmed = value.trim();
    if (trimmed.length === 0) continue;
    if (trimmed === "surface.call" || trimmed === "goat_call" || trimmed === "goat_surface_call") {
      for (const nestedKey of ["args", "arguments", "input"] as const) {
        const nested = extractGoatCallTarget(record[nestedKey], depth + 1);
        if (nested !== undefined) return nested;
      }
      return undefined;
    }
    return trimmed;
  }
  if (typeof record.resource === "string" && typeof record.verb === "string") {
    const resource = record.resource.trim();
    const verb = record.verb.trim();
    if (resource.length > 0 && verb.length > 0) {
      return `${resource}.${verb}`;
    }
  }
  return undefined;
}

export function isScreenTargetPath(target: string | undefined): boolean {
  if (typeof target !== "string") return false;
  const trimmed = target.trim();
  return trimmed === "screen.run" || trimmed === "goat_screen_run";
}

export type GoatScreenCallKind = "direct" | "goat_call";

export function detectGoatScreenCall(options: {
  readonly candidates: ReadonlyArray<string | undefined>;
  readonly inputs?: ReadonlyArray<unknown>;
  readonly patterns?: ReadonlyArray<string>;
  readonly goatServer?: string;
}): GoatScreenCallKind | undefined {
  for (const candidate of options.candidates) {
    const tool = extractGoatToolName(candidate, options.goatServer);
    if (tool === undefined) continue;
    const lower = tool.toLowerCase();
    if (lower === "goat_screen_run") return "direct";
    if (lower === "goat_call") {
      for (const input of options.inputs ?? []) {
        if (isScreenTargetPath(extractGoatCallTarget(input))) return "goat_call";
      }
      for (const pattern of options.patterns ?? []) {
        if (isScreenTargetPath(pattern)) return "goat_call";
      }
    }
  }
  return undefined;
}

export function isNonCacheableGoatTool(tool: string | undefined): boolean {
  if (typeof tool !== "string") return false;
  const lower = tool.trim().toLowerCase();
  return (
    lower === "goat_screen_run" ||
    lower === "goat_call" ||
    lower === "goat_run" ||
    lower === "goat_code_run"
  );
}

/**
 * True when any candidate names a GOAT screen tool or a generic GOAT dispatcher/runner
 * (`goat_call`, `goat_run`, `goat_code_run`) regardless of whether input arguments arrived yet.
 * Session-wide approval caching (`acceptForSession`/`acceptAlways`) must NEVER be allowed for
 * these tools because a cached `goat_call` grant would silently approve later `screen.run` calls.
 */
export function isNonCacheableGoatApproval(options: {
  readonly candidates: ReadonlyArray<string | undefined>;
  readonly goatServer?: string;
}): boolean {
  for (const candidate of options.candidates) {
    const tool = extractGoatToolName(candidate, options.goatServer);
    if (isNonCacheableGoatTool(tool)) {
      return true;
    }
  }
  return false;
}

export interface FormattedApproval {
  readonly summary: string;
  readonly prompt: string;
  readonly reason?: string;
  readonly isScreen: boolean;
  readonly nonCacheable: boolean;
}

export function formatGoatScreenApproval(kind: GoatScreenCallKind, callId: string): FormattedApproval {
  const tool = kind === "direct" ? "goat.goat_screen_run" : "goat.goat_call (screen.run)";
  const cleanId = sanitizeApprovalPart(callId);
  return {
    summary: "Screen tool",
    prompt: "Screen tool",
    reason: cleanId.length > 0 ? `Tool: ${tool}; call ${cleanId}` : `Tool: ${tool}`,
    isScreen: true,
    nonCacheable: true,
  };
}

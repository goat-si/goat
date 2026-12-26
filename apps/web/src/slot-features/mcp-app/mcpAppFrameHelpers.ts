import { isKnownTurnItem } from "@goat2/contracts-rs";
import { normalizeSafeExternalHttpUrl } from "@goat2/client/html-render";
import { injectMcpAppCsp, type McpAppCsp } from "@goat2/client/mcp-app";
import { injectSandboxEgressLockdown } from "@goat2/client/sandbox-lockdown";
import type { CommandResult, LogLine } from "../../host/wire.ts";
import { currentHostOrigin } from "../../lib/liveVisual/liveVisualLinkGuard.ts";

export interface McpAppToolResultPayload {
  readonly content: ReadonlyArray<unknown>;
  readonly structuredContent?: Record<string, unknown> | undefined;
  readonly isError?: boolean | undefined;
}

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const UNSAFE_SCHEME_RE = /^\s*(?:javascript|vbscript|file):/i;
const HAS_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;

/**
 * Validates that a URL is safe to mount in a sandboxed MCP App iframe.
 * Rejects javascript:, vbscript:, file:, control characters, protocol-relative paths,
 * and non-web schemes such as ui://.
 */
export function sanitizeMcpAppUrl(raw: string | null | undefined): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  if (UNSAFE_SCHEME_RE.test(trimmed)) return null;
  if (trimmed.startsWith("//") || trimmed.startsWith("/\\") || trimmed.startsWith("\\/")) {
    return null;
  }
  if (/^data:text\/html\b/i.test(trimmed)) {
    return trimmed;
  }
  if (/^blob:/i.test(trimmed)) {
    try {
      const parsed = new URL(trimmed);
      return parsed.protocol === "blob:" ? trimmed : null;
    } catch {
      return null;
    }
  }
  if (trimmed.startsWith("/")) {
    return trimmed;
  }
  if (!HAS_SCHEME_RE.test(trimmed)) {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return parsed.toString();
    }
    return null;
  } catch {
    return null;
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isJsonRpcId(value: unknown): value is string | number {
  return typeof value === "string" || (typeof value === "number" && Number.isFinite(value));
}

/** Maps host refusals to sanitized messages so internal host details are never exposed to untrusted iframes. */
export function sanitizeMcpAppHostError(result: CommandResult): string {
  switch (result.error?.reason) {
    case "not-an-app":
      return "This item does not belong to an MCP app.";
    case "provider-unsupported":
      return "This provider does not support MCP app requests.";
    case "session-stopped":
      return "The session is no longer running.";
    case "tool-not-callable":
      return "This app cannot call that tool.";
    case "unsupported-content":
      return "The requested content format is not supported.";
    default:
      return "Host request failed.";
  }
}

export function normalizeToolResultPayload(raw: unknown): McpAppToolResultPayload | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (isRecord(raw) && Array.isArray(raw.content)) {
    return {
      content: raw.content,
      ...(isRecord(raw.structuredContent) ? { structuredContent: raw.structuredContent } : {}),
      ...(raw.isError === true ? { isError: true } : {}),
    };
  }
  if (typeof raw === "string") {
    return { content: [{ type: "text", text: raw }] };
  }
  if (isRecord(raw)) {
    return { content: [], structuredContent: raw };
  }
  return undefined;
}

export function extractToolCallFromLines(
  lines: ReadonlyArray<LogLine>,
  itemId: string | undefined,
): { readonly arguments: unknown; readonly result: McpAppToolResultPayload | undefined } | null {
  if (!itemId || lines.length === 0) return null;
  for (let idx = lines.length - 1; idx >= 0; idx -= 1) {
    const line = lines[idx];
    if (!line || line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.id !== itemId || item.type !== "dynamic_tool") continue;
    return {
      arguments: item.input,
      result: normalizeToolResultPayload(item.output),
    };
  }
  return null;
}

export function resolveSafeMcpExternalLinkUrl(raw: unknown): string | null {
  return (
    normalizeSafeExternalHttpUrl(raw, {
      currentOrigin: currentHostOrigin() ?? null,
    }) ?? null
  );
}

export function hashInlineHtmlKey(html: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < html.length; i += 1) {
    hash ^= html.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return `doc:${html.length}:${(hash >>> 0).toString(16)}`;
}

/** Enforces CSP (and offline egress lockdown when no connect/frame domains are declared) on inline props.html. */
export function hardenMcpAppInlineHtml(html: string, csp: McpAppCsp | undefined): string {
  const isOfflineApp =
    (csp?.connectDomains?.length ?? 0) === 0 &&
    (csp?.frameDomains?.length ?? 0) === 0;
  const hardened = isOfflineApp ? injectSandboxEgressLockdown(html) : html;
  return injectMcpAppCsp(hardened, csp);
}

export function extractMessageText(params: Record<string, unknown>): string | null {
  if (params.role !== undefined && params.role !== "user") {
    return null;
  }
  if (typeof params.text === "string") {
    const trimmed = params.text.trim();
    return trimmed.length > 0 ? trimmed : null;
  }
  if (params.content === undefined) return null;
  const blocks = Array.isArray(params.content) ? params.content : [params.content];
  if (blocks.length === 0) return null;
  const parts: string[] = [];
  for (const block of blocks) {
    if (!isRecord(block) || block.type !== "text" || typeof block.text !== "string") {
      return null;
    }
    parts.push(block.text);
  }
  const joined = parts.join("\n").trim();
  return joined.length > 0 ? joined : null;
}

/**
 * Validates that a postMessage event origin matches the mounted MCP App iframe's expected origin.
 * Allows `"null"` only for sandboxed srcDoc / data: / blob: / opaque-origin iframes without
 * `allow-same-origin`, and requires an exact origin match for http(s) / same-origin URLs.
 */
export function isAllowedMcpAppMessageOrigin(input: {
  readonly eventOrigin: string;
  readonly resolvedSrc: string | null;
  readonly resolvedHtml: string | null;
  readonly sandbox: string;
  readonly hostOrigin?: string;
}): boolean {
  const { eventOrigin, resolvedSrc, resolvedHtml, sandbox } = input;
  const hasSameOrigin = /\ballow-same-origin\b/i.test(sandbox);
  const isOpaqueDoc =
    resolvedHtml !== null ||
    (resolvedSrc !== null && (/^data:/i.test(resolvedSrc) || /^blob:/i.test(resolvedSrc)));
  if (isOpaqueDoc) {
    return !hasSameOrigin && eventOrigin === "null";
  }
  if (resolvedSrc !== null) {
    const hostOrigin =
      input.hostOrigin ?? (typeof window !== "undefined" ? window.location.origin : "");
    let expectedOrigin: string | null = null;
    try {
      const parsed = resolvedSrc.startsWith("/")
        ? hostOrigin
          ? new URL(resolvedSrc, hostOrigin)
          : null
        : new URL(resolvedSrc);
      if (parsed && (parsed.protocol === "http:" || parsed.protocol === "https:")) {
        expectedOrigin = parsed.origin;
      }
    } catch {
      expectedOrigin = null;
    }
    if (hasSameOrigin) {
      return expectedOrigin !== null && eventOrigin === expectedOrigin;
    }
    // Sandboxed without allow-same-origin: browsers deliver opaque origin "null"; also accept
    // the exact resolved iframe URL origin, rejecting any forged cross-origin sender.
    return eventOrigin === "null" || (expectedOrigin !== null && eventOrigin === expectedOrigin);
  }
  return false;
}

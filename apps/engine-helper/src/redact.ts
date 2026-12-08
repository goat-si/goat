import type { EngineHost } from "./engine.ts";
import type { EngineEvent, ExternalMcpServer, LaunchSpec, McpEndpoint } from "./protocol.ts";
import { imageBlockFromBase64 } from "./toolImages.ts";

/**
 * Minimum trimmed length for generic environment / external MCP / extra secrets to be added to
 * exact-match redaction, matching `goat2-engine-api` and host `ApprovalValues`. Prevents short
 * values (`"1"`, `"a"`, `"true"`) from corrupting normal engine output.
 */
export const MIN_REDACTABLE_SECRET_LEN = 8;

const ENV_SECRET_NAME = /(?:token|secret|password|api[_-]?key|credential|authorization)/i;
const EXTERNAL_MCP_SECRET_ENV_NAME =
  /token|secret|passw|session|cookie|credential|authoriz|^auth$|api[-_]?key|csrf|xsrf|otp|cvc|cvv/i;
const SENSITIVE_OBJECT_KEY =
  /^(?:authorization|x[_-]api[_-]?key|api[_-]?key|password|passwd|client[_-]?secret|secret|(?:access|bearer|refresh|id|session|auth|csrf|xsrf)[_-]?token|token|set[_-]?cookie|cookie)$/i;
const BEARER_TOKEN_PATTERN = /Bearer\s+[^\s"']+/gi;
const BEARER_HEADER_VALUE = /^Bearer\s+(\S+)$/i;
const BEARER_TAIL_PATTERN = /Bearer(?:\s+[^\s"']*)?$/i;
const BEARER_OPEN_TOKEN_PATTERN = /Bearer\s+([^\s"']+)$/i;
const LEADING_TOKEN_CHARS = /^[^\s"']+/;
const BEARER_HOLDBACK_MAX = 256;
const BEARER_PREFIX = "bearer";

/**
 * Whether `value` is a tool image block whose `data` is image bytes: `{type: "image", mimeType,
 * data}` with base64 that decodes to a PNG, JPEG, GIF or WebP of the declared raster type. Its
 * `data` is binary, not text: exact-match secret rules would only corrupt the image (an 8+ byte
 * secret can occur in base64 by chance), so redaction leaves it alone and still walks the other
 * fields. Anything else under `data` (text, a non-image payload) is redacted as before.
 */
function isImageDataBlock(value: Record<string, unknown>): boolean {
  if (value.type !== "image" || typeof value.data !== "string" || typeof value.mimeType !== "string") return false;
  const declared = value.mimeType.trim().toLowerCase().replace("image/jpg", "image/jpeg");
  return imageBlockFromBase64(value.data)?.mimeType === declared;
}

export interface SafeHostParams {
  readonly mcp?: McpEndpoint | null;
  readonly launch?: LaunchSpec | null;
  readonly externalMcpServers?: ReadonlyArray<ExternalMcpServer>;
}

export interface CreateSafeHostOptions {
  /** Session or auth parameters carrying MCP credentials, launch env, and external MCP servers. */
  readonly params?: SafeHostParams;
  /** Additional secrets (e.g. resolved API key, generated server password). Filtered to >= 8 trimmed chars. */
  readonly extraSecrets?: ReadonlyArray<string | undefined | null>;
  /** Base environment inspected alongside `params.launch?.env` (defaults to `process.env`). */
  readonly env?: Readonly<Record<string, string | undefined>>;
  /**
   * How many trailing bytes to hold back while streaming deltas to guard against split secrets:
   * - `"window"` (default): retain `maxSecretLen - 1` trailing bytes (OpenCode / Cursor behavior).
   * - `"prefix"`: retain only the longest suffix that matches a proper prefix of a known secret
   *   (Muse behavior, so short reasoning/text deltas stream immediately without splitting).
   */
  readonly deltaHoldback?: "window" | "prefix";
  /**
   * Optional post-redaction hook to restore helper-owned fixed-vocabulary envelope fields
   * (e.g. Muse protocol enums and GOAT-generated request handles) after deep redaction.
   */
  readonly preserveEnvelope?: (original: EngineEvent, redacted: EngineEvent) => EngineEvent;
}

/** Non-poisoning external MCP secret values for engine output redactors (mirrors `goat2-engine-api`). */
export function redactableExternalMcpSecrets(
  servers: ReadonlyArray<ExternalMcpServer> | undefined,
): string[] {
  const out: string[] = [];
  for (const server of servers ?? []) {
    if (server.transport === "http") {
      for (const value of Object.values(server.headers)) {
        if (value.trim().length >= MIN_REDACTABLE_SECRET_LEN) out.push(value);
      }
    } else {
      for (const [key, value] of Object.entries(server.env)) {
        if (
          value.trim().length >= MIN_REDACTABLE_SECRET_LEN &&
          EXTERNAL_MCP_SECRET_ENV_NAME.test(key)
        ) {
          out.push(value);
        }
      }
    }
  }
  return out;
}

function collectOrderedSecrets(options: CreateSafeHostOptions): string[] {
  const secrets = new Set<string>();
  const { params, extraSecrets, env } = options;

  // Explicit MCP bearer token is always redacted when non-empty (even if short in tests).
  const bearerToken = params?.mcp?.bearerToken;
  if (typeof bearerToken === "string" && bearerToken.trim().length > 0) {
    secrets.add(bearerToken);
  }

  for (const secret of extraSecrets ?? []) {
    if (typeof secret === "string" && secret.trim().length >= MIN_REDACTABLE_SECRET_LEN) {
      secrets.add(secret);
    }
  }

  const combinedEnv: Record<string, string | undefined> = {
    ...(env ?? process.env),
    ...params?.launch?.env,
  };
  for (const [key, value] of Object.entries(combinedEnv)) {
    if (
      typeof value === "string" &&
      value.trim().length >= MIN_REDACTABLE_SECRET_LEN &&
      ENV_SECRET_NAME.test(key)
    ) {
      secrets.add(value);
    }
  }

  for (const value of redactableExternalMcpSecrets(params?.externalMcpServers)) {
    secrets.add(value);
    const bearerMatch = BEARER_HEADER_VALUE.exec(value.trim());
    if (bearerMatch?.[1] && bearerMatch[1].length >= MIN_REDACTABLE_SECRET_LEN) {
      secrets.add(bearerMatch[1]);
    }
  }

  // Sort longest-first so shorter substring secrets cannot poison longer secrets.
  return [...secrets].sort((a, b) => b.length - a.length);
}

function bearerHoldbackStart(prefix: string): number {
  const match = BEARER_TAIL_PATTERN.exec(prefix);
  if (match) return match.index;
  const lower = prefix.toLowerCase();
  for (let len = Math.min(BEARER_PREFIX.length - 1, lower.length); len >= 1; len--) {
    if (lower.endsWith(BEARER_PREFIX.slice(0, len))) {
      return prefix.length - len;
    }
  }
  return prefix.length;
}

function secretPrefixHoldback(text: string, orderedSecrets: ReadonlyArray<string>): number {
  let hold = 0;
  for (const secret of orderedSecrets) {
    const maxLen = Math.min(secret.length - 1, text.length);
    for (let len = maxLen; len > hold; len--) {
      if (text.endsWith(secret.slice(0, len))) {
        hold = len;
        break;
      }
    }
  }
  return hold;
}

export interface SafeEngineHost extends EngineHost {
  /** Flush any buffered delta tail for `itemId` immediately (e.g. when a streamed item ends without an `item_completed` event). */
  flushItem(itemId: string): void;
}

type PendingDelta = {
  turnId: string;
  text: string;
  streamKind?: Extract<EngineEvent, { type: "content_delta" }>["streamKind"];
  /** True after an oversized open `Bearer <token>` flushed `"Bearer [redacted]"`, dropping remaining token bytes until the next delimiter. */
  inBearerToken?: boolean;
};

/**
 * Wrap an `EngineHost` so every emitted event, streamed delta, log line, and fatal failure reason
 * is scrubbed of known credentials, `Bearer <token>` patterns, and sensitive object keys.
 */
export function createSafeHost(host: EngineHost, options: CreateSafeHostOptions = {}): SafeEngineHost {
  const orderedSecrets = collectOrderedSecrets(options);

  const redactString = (value: string): string => {
    let result = value;
    for (const secret of orderedSecrets) {
      result = result.replaceAll(secret, "[redacted]");
    }
    return result.replace(BEARER_TOKEN_PATTERN, "Bearer [redacted]");
  };

  const redactValue = (value: unknown): unknown => {
    if (typeof value === "string") return redactString(value);
    if (Array.isArray(value)) return value.map(redactValue);
    if (value && typeof value === "object") {
      const record = value as Record<string, unknown>;
      const imageData = isImageDataBlock(record);
      return Object.fromEntries(
        Object.entries(record).map(([k, v]) => [
          k,
          imageData && k === "data"
            ? v
            : SENSITIVE_OBJECT_KEY.test(k) && typeof v !== "boolean"
              ? "[redacted]"
              : redactValue(v),
        ]),
      );
    }
    return value;
  };

  const redactEvent = (event: EngineEvent): EngineEvent => {
    const redacted = redactValue(event) as EngineEvent;
    return options.preserveEnvelope ? options.preserveEnvelope(event, redacted) : redacted;
  };

  // Retain a suffix across deltas so credentials (or Bearer tokens) split between chunks cannot escape.
  const pending = new Map<string, PendingDelta>();
  const keep = Math.max(0, ...orderedSecrets.map((secret) => secret.length - 1));
  const openBearerThreshold = Math.max(BEARER_HOLDBACK_MAX, keep);

  const emitDelta = (entry: PendingDelta, id: string, text: string) => {
    if (!text) return;
    const deltaEvent: EngineEvent =
      entry.streamKind === undefined
        ? { type: "text_delta", turnId: entry.turnId, itemId: id, text }
        : {
            type: "content_delta",
            turnId: entry.turnId,
            itemId: id,
            streamKind: entry.streamKind,
            text,
          };
    host.emit(redactEvent(deltaEvent));
  };

  const flush = (id: string, final: boolean) => {
    const entry = pending.get(id);
    if (!entry) return;

    if (!final) {
      const openBearer = BEARER_OPEN_TOKEN_PATTERN.exec(entry.text);
      if (openBearer && openBearer[1]!.length >= openBearerThreshold) {
        const prefixWithRedactedBearer = `${entry.text.slice(0, openBearer.index)}Bearer [redacted]`;
        entry.text = "";
        entry.inBearerToken = true;
        emitDelta(entry, id, prefixWithRedactedBearer);
        return;
      }
    }

    const holdback =
      options.deltaHoldback === "prefix" ? secretPrefixHoldback(entry.text, orderedSecrets) : keep;
    let limit = final ? entry.text.length : Math.max(0, entry.text.length - holdback);
    if (!final && limit > 0) {
      let adjusted = true;
      while (adjusted && limit > 0) {
        adjusted = false;
        for (const secret of orderedSecrets) {
          const searchFrom = Math.max(0, limit - secret.length + 1);
          const index = entry.text.indexOf(secret, searchFrom);
          if (index >= 0 && index < limit && index + secret.length > limit) {
            limit = index;
            adjusted = true;
          }
        }
        const bearerStart = bearerHoldbackStart(entry.text.slice(0, limit));
        if (bearerStart < limit) {
          limit = bearerStart;
          adjusted = true;
        }
      }
    }
    const prefix = entry.text.slice(0, limit);
    entry.text = entry.text.slice(limit);
    emitDelta(entry, id, prefix);
    if (final) {
      entry.inBearerToken = false;
      pending.delete(id);
    }
  };

  const flushAll = () => {
    for (const id of [...pending.keys()]) flush(id, true);
  };

  return {
    now: () => host.now(),
    emit: (event) => {
      if (event.type === "text_delta" || event.type === "content_delta") {
        const incomingKind = event.type === "content_delta" ? event.streamKind : undefined;
        const existing = pending.get(event.itemId);
        if (existing && (existing.streamKind !== incomingKind || existing.turnId !== event.turnId)) {
          flush(event.itemId, true);
        }
        const entry = pending.get(event.itemId) ?? {
          turnId: event.turnId,
          text: "",
          ...(incomingKind !== undefined ? { streamKind: incomingKind } : {}),
        };
        let incomingText = event.text;
        if (entry.inBearerToken) {
          const consumed = LEADING_TOKEN_CHARS.exec(incomingText)?.[0].length ?? 0;
          incomingText = incomingText.slice(consumed);
          if (incomingText.length === 0) {
            pending.set(event.itemId, entry);
            return;
          }
          entry.inBearerToken = false;
        }
        entry.text += incomingText;
        pending.set(event.itemId, entry);
        flush(event.itemId, false);
        return;
      }
      if (event.type === "item_completed") flush(event.item.id, true);
      if (event.type === "turn_finished" || event.type === "exited") flushAll();
      host.emit(redactEvent(event));
    },
    log: (level, message) => host.log(level, redactString(message)),
    fail: (reason) => {
      flushAll();
      host.fail(redactString(reason));
    },
    flushItem: (itemId) => {
      flush(itemId, true);
    },
  };
}

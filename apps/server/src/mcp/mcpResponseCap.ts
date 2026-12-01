// Caps a read-only tool's text result so one listing cannot fill a model's context. A write's
// response names what it did, such as a task id, so writes stay whole; goat_call and goat_eval
// dispatch, so each read they run is capped on its own. Binary blocks pass through untouched.
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { McpSchema } from "effect/ai";

import { McpInvocationContext } from "./McpInvocationContext.ts";

export const MCP_RESPONSE_MAX_BYTES = 32_768;
/** Antigravity's Gemini turns carry every tool result, so its sessions get a tighter cap. */
export const MCP_COMPACT_RESPONSE_MAX_BYTES = 8_192;

/** Kept from a cut JSON result, so the caller can still page on. */
const PAGING_KEYS = [
  "nextCursor",
  "cursor",
  "hasMore",
  "nextOffset",
  "nextPosition",
  "earlierPosition",
  "tailStartPosition",
  "nextTextOffset",
  "total",
  "totalCount",
];
const MAX_PAGING_VALUE_BYTES = 1_024;

type ToolResult = McpSchema.CallToolResult | McpSchema.InputRequired;
type ContentBlock = McpSchema.CallToolResult["content"][number];
type TextBlock = Extract<ContentBlock, { readonly type: "text" }>;

const isText = (block: ContentBlock): block is TextBlock => block.type === "text";
const bytesOf = (text: string) => Buffer.byteLength(text, "utf8");

/** The longest prefix of text that fits in maxBytes of UTF-8, never splitting a character. */
const utf8Prefix = (text: string, maxBytes: number) => {
  let bytes = 0;
  let end = 0;
  for (const character of text) {
    bytes += bytesOf(character);
    if (bytes > maxBytes) break;
    end += character.length;
  }
  return text.slice(0, end);
};

const parseObject = (text: string): Record<string, unknown> | undefined => {
  try {
    const parsed: unknown = JSON.parse(text);
    return typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : undefined;
  } catch {
    return undefined;
  }
};

const pagingOf = (source: Record<string, unknown> | undefined) =>
  Object.fromEntries(
    PAGING_KEYS.flatMap((key) => {
      const value = source?.[key];
      return (typeof value === "string" && bytesOf(value) <= MAX_PAGING_VALUE_BYTES) ||
        typeof value === "number" ||
        typeof value === "boolean"
        ? [[key, value]]
        : [];
    }),
  );

/**
 * The result itself when its text fits in maxBytes, otherwise a truncation envelope that does.
 * The envelope is an error result: a client validating structured results against the tool's
 * output schema skips error results, and the hint says the call itself completed.
 */
export const capToolResult = (
  result: McpSchema.CallToolResult,
  maxBytes: number,
): McpSchema.CallToolResult => {
  const text = result.content
    .filter(isText)
    .map((block) => block.text)
    .join("\n");
  const structured =
    result.structuredContent === undefined ? undefined : JSON.stringify(result.structuredContent);
  // Clients show one form or the other, usually the same JSON twice; judge the larger.
  const originalBytes = Math.max(bytesOf(text), structured === undefined ? 0 : bytesOf(structured));
  if (originalBytes <= maxBytes) return result;
  const original = structured ?? text;
  const base = {
    truncated: true,
    originalBytes,
    maxBytes,
    ...pagingOf(
      typeof result.structuredContent === "object" && result.structuredContent !== null
        ? (result.structuredContent as Record<string, unknown>)
        : parseObject(text),
    ),
    hint: `The call completed, but its ${originalBytes}-byte response was cut to ${maxBytes} bytes. Ask for less: a smaller limit, a narrower filter, or the next page.`,
  };
  const encode = (preview: string) => JSON.stringify({ ...base, preview });
  let preview = utf8Prefix(original, Math.max(0, maxBytes - bytesOf(encode(""))));
  // JSON escaping can grow the preview; shrink it until the whole envelope fits.
  for (let over = bytesOf(encode(preview)) - maxBytes; over > 0 && preview.length > 0;) {
    preview = utf8Prefix(preview, Math.max(0, bytesOf(preview) - over));
    over = bytesOf(encode(preview)) - maxBytes;
  }
  const envelope = { ...base, preview };
  return new McpSchema.CallToolResult({
    ...(result._meta === undefined ? {} : { _meta: result._meta }),
    isError: true,
    content: [
      { type: "text", text: JSON.stringify(envelope) },
      ...result.content.filter((block) => !isText(block)),
    ],
    structuredContent: envelope,
  });
};

/** The byte cap for a provider driver: tighter for Antigravity. */
export const responseCapForDriver = (providerDriver: string | undefined): number =>
  providerDriver === "antigravity" ? MCP_COMPACT_RESPONSE_MAX_BYTES : MCP_RESPONSE_MAX_BYTES;

/**
 * The byte cap for an agent thread session: tighter for Antigravity.
 * Non-thread callers (such as server-to-server remote host RPCs) decode typed results directly
 * and rely on the calling server's thread boundary to cap what reaches an agent.
 */
const responseCapFor = (
  scope: Option.Option<McpInvocationContext["Service"]>,
): number | undefined =>
  Option.isSome(scope) && scope.value.thread !== undefined
    ? responseCapForDriver(scope.value.thread.providerDriver)
    : undefined;

/**
 * Read-only tools that enforce their own caller-aware byte budget, pagination cursors, and
 * child-result acknowledgement semantics. Wrapping them post-hoc could truncate a response after
 * delivery was already acknowledged or drop nested per-item cursors.
 */
const SELF_BUDGETED_READ_TOOLS = new Set(["goat_thread_read", "goat_host_status"]);

/** A read-only registration whose call results are capped for agent threads by responseCapFor. */
export const cappedResponseRegistration = <
  P,
  E,
  R,
  Registration extends {
    readonly tool: McpSchema.Tool;
    readonly handle: (payload: P) => Effect.Effect<ToolResult, E, R>;
  },
>(
  registration: Registration,
): Registration =>
  registration.tool.annotations?.readOnlyHint !== true ||
  SELF_BUDGETED_READ_TOOLS.has(registration.tool.name)
    ? registration
    : {
        ...registration,
        // The tool's own span already covers the call, so this wrapper adds none.
        handle: Effect.fnUntraced(function* (payload: P) {
          const result = yield* registration.handle(payload);
          if (result instanceof McpSchema.InputRequired) return result;
          const scope = yield* Effect.serviceOption(McpInvocationContext);
          const cap = responseCapFor(scope);
          return cap === undefined ? result : capToolResult(result, cap);
        }),
      };

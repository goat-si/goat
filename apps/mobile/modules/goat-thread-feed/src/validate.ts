/**
 * Row schema validation helpers shared by the TypeScript row mappers (`goatBotNativeRowMapper.ts`,
 * `threadFeedNativeRows.ts`) and the reference test-harness reducer (`reducer.ts`).
 *
 * Production row reduction, ordering, UTF-16 lane splicing, and diffing live in the Rust SSOT
 * (`crates/goat2-client-core/src/projection/reducer.rs`).
 */
import {
  APPROVAL_DECISIONS,
  FEED_ROW_KINDS,
  STATUS_TONES,
  TEXT_LANES_BY_KIND,
  WORK_STATUSES,
  type FeedRow,
  type FeedRowKind,
  type TextLane,
} from "./contract.ts";

type FieldType =
  | "string"
  | "boolean"
  | "count"
  | "height"
  | "status"
  | "tone"
  | "url"
  | "strings"
  | "decisions"
  | "planItems"
  | "mediaItems"
  | "actions";

export interface KindSchema {
  readonly required: Readonly<Record<string, FieldType>>;
  readonly optional: Readonly<Record<string, FieldType>>;
}

/** Required and optional fields per kind; unknown extra fields are ignored (newer senders). */
export const ROW_SCHEMA: Readonly<Record<FeedRowKind, KindSchema>> = {
  user: { required: {}, optional: { pending: "boolean", timestamp: "string", meta: "string", actions: "actions" } },
  assistant: {
    required: {},
    optional: { streaming: "boolean", model: "string", meta: "string", actions: "actions" },
  },
  reasoning: { required: {}, optional: { collapsed: "boolean", label: "string" } },
  tool: {
    required: { title: "string", status: "status" },
    optional: { summary: "string", collapsed: "boolean", finished: "boolean" },
  },
  diff: { required: { path: "string", additions: "count", deletions: "count" }, optional: { turnId: "string" } },
  plan: { required: { title: "string", items: "planItems" }, optional: {} },
  approval: {
    required: { requestId: "string", title: "string", decisions: "decisions", labels: "strings" },
    optional: { detail: "string", command: "string", resolved: "boolean" },
  },
  subagent: {
    required: { threadId: "string", title: "string", status: "status" },
    optional: { detail: "string", canSteer: "boolean", steerLabel: "string" },
  },
  artifact: {
    required: { artifactId: "string", title: "string" },
    optional: { subtitle: "string", templateId: "string", templateLabel: "string" },
  },
  media: { required: { items: "mediaItems" }, optional: {} },
  status: { required: { tone: "tone" }, optional: {} },
  separator: { required: { label: "string" }, optional: {} },
  botActivity: {
    required: { threadId: "string", title: "string", status: "status" },
    optional: { machine: "string", detail: "string" },
  },
  htmlRender: {
    required: { uri: "url", title: "string", height: "height" },
    optional: { preloadScript: "string", themeScript: "string", restoreLabel: "string" },
  },
  mcpApp: {
    required: { title: "string", appUri: "url", document: "string", frameDomains: "strings", height: "height" },
    optional: { restoreLabel: "string" },
  },
};

export const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

export const isCount = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

/**
 * An http(s) URL with a host and no user info, control characters or whitespace. Matches the Rust
 * SSOT predicate (`goat2_client_core::projection::is_http_url`).
 */
export function isHttpUrl(value: string): boolean {
  const lower = value.toLowerCase();
  const rest = lower.startsWith("https://")
    ? value.slice(8)
    : lower.startsWith("http://")
      ? value.slice(7)
      : null;
  if (rest === null) return false;
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x20 || code === 0x7f) return false;
  }
  let end = rest.length;
  for (const stop of ["/", "?", "#"]) {
    const at = rest.indexOf(stop);
    if (at !== -1 && at < end) end = at;
  }
  const authority = rest.slice(0, end);
  return authority.length > 0 && !authority.includes("@");
}

function fieldIsValid(type: FieldType, value: unknown): boolean {
  switch (type) {
    case "string":
      return typeof value === "string";
    case "boolean":
      return typeof value === "boolean";
    case "count":
      return isCount(value);
    case "height":
      return typeof value === "number" && Number.isFinite(value) && value > 0;
    case "status":
      return typeof value === "string" && (WORK_STATUSES as ReadonlyArray<string>).includes(value);
    case "tone":
      return typeof value === "string" && (STATUS_TONES as ReadonlyArray<string>).includes(value);
    case "url":
      return typeof value === "string" && isHttpUrl(value);
    case "strings":
      return Array.isArray(value) && value.every((item) => typeof item === "string");
    case "decisions":
      return (
        Array.isArray(value) &&
        value.length > 0 &&
        new Set(value).size === value.length &&
        value.every((item) => (APPROVAL_DECISIONS as ReadonlyArray<unknown>).includes(item))
      );
    case "planItems":
      return (
        Array.isArray(value) &&
        value.every(
          (item) =>
            isObject(item) &&
            typeof item.text === "string" &&
            (item.state === "pending" || item.state === "active" || item.state === "done"),
        )
      );
    case "mediaItems":
      return (
        Array.isArray(value) &&
        value.every(
          (item) =>
            isObject(item) &&
            typeof item.id === "string" &&
            typeof item.label === "string" &&
            (item.kind === "image" || item.kind === "video" || item.kind === "file"),
        )
      );
    case "actions":
      return (
        Array.isArray(value) &&
        value.every(
          (item) =>
            isObject(item) &&
            typeof item.id === "string" &&
            item.id.length > 0 &&
            typeof item.label === "string" &&
            (item.symbol === undefined || typeof item.symbol === "string"),
        )
      );
  }
}

function laneIsValid(value: unknown): value is TextLane {
  return isObject(value) && isCount(value.base) && typeof value.value === "string";
}

/** The row if it satisfies its kind's schema, else null. */
export function validateRow(value: unknown): FeedRow | null {
  if (!isObject(value) || typeof value.id !== "string" || value.id.length === 0) return null;
  const kind = value.kind;
  if (typeof kind !== "string" || !(FEED_ROW_KINDS as ReadonlyArray<string>).includes(kind)) return null;
  const rowKind = kind as FeedRowKind;
  for (const lane of ["text", "output"] as const) {
    if (value[lane] === undefined) continue;
    if (!TEXT_LANES_BY_KIND[rowKind].includes(lane) || !laneIsValid(value[lane])) return null;
  }
  const schema = ROW_SCHEMA[rowKind];
  for (const [field, type] of Object.entries(schema.required)) {
    if (!fieldIsValid(type, value[field])) return null;
  }
  for (const [field, type] of Object.entries(schema.optional)) {
    if (value[field] !== undefined && !fieldIsValid(type, value[field])) return null;
  }
  // Every approval button has a localized title.
  if (rowKind === "approval" && (value.labels as unknown[]).length !== (value.decisions as unknown[]).length) return null;
  return value as unknown as FeedRow;
}

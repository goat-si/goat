// Pure Zone-A parser and zero-egress validator for the Declarative GenUI Interactive Card Protocol (PRD Part 6).
import type {
  GenUiAlign,
  GenUiButtonVariant,
  GenUiCardSpec,
  GenUiComputedOp,
  GenUiConditionOp,
  GenUiDirection,
  GenUiIntent,
  GenUiJustify,
  GenUiKeyValueItem,
  GenUiListItem,
  GenUiListStyle,
  GenUiNode,
  GenUiSelectOption,
  GenUiSpacing,
  GenUiStateBinding,
  GenUiStateValue,
  GenUiTabItem,
  GenUiTableColumn,
  GenUiTextStyle,
  GenUiTone,
} from "@goat2/contracts-rs";
import { isRecord as isPlainObject } from "../shared/records.ts";
import { fail, GenUiReject, uniqueBy } from "./reject.ts";

// This package builds without DOM or Node types; browser, Electron and Hermes provide this encoder.
declare const TextEncoder: new () => { encode(input: string): Uint8Array };

const GENUI_PROTOCOL_VERSION = 1;
const MAX_CARD_BYTES = 65_536;
const MAX_NODES = 256;
const MAX_DEPTH = 8;
const MAX_BINDINGS = 128;
const MAX_INTENTS = 64;
const MAX_STATE_ENTRIES = 128;
const MAX_STRING_CHARS = 4_096;
const MAX_COLLECTION_ITEMS = 100;

const FORBIDDEN_KEYS: ReadonlySet<string> = new Set([
  "__proto__",
  "constructor",
  "prototype",
  "tostring",
  "valueof",
  "hasownproperty",
]);

const EGRESS_AND_SCRIPT_MARKERS: readonly string[] = [
  "http://",
  "https://",
  "javascript:",
  "vbscript:",
  "data:",
  "blob:",
  "file:",
  "about:",
  "url(",
  "@import",
  "<script",
  "<iframe",
  "<object",
  "<embed",
];

const SPACING_SET: ReadonlySet<string> = new Set<GenUiSpacing>(["compact", "default", "relaxed"]);
const DIRECTION_SET: ReadonlySet<string> = new Set<GenUiDirection>(["vertical", "horizontal"]);
const ALIGN_SET: ReadonlySet<string> = new Set<GenUiAlign>(["start", "center", "end", "stretch"]);
const JUSTIFY_SET: ReadonlySet<string> = new Set<GenUiJustify>(["start", "center", "end", "between"]);
const TONE_SET: ReadonlySet<string> = new Set<GenUiTone>(["neutral", "muted", "info", "danger"]);
const BUTTON_VARIANT_SET: ReadonlySet<string> = new Set<GenUiButtonVariant>(["primary", "secondary", "ghost", "danger"]);
const TEXT_STYLE_SET: ReadonlySet<string> = new Set<GenUiTextStyle>(["body", "muted", "caption", "mono"]);
const LIST_STYLE_SET: ReadonlySet<string> = new Set<GenUiListStyle>(["unordered", "ordered", "checklist"]);
const CONDITION_OP_SET: ReadonlySet<string> = new Set<GenUiConditionOp>(["truthy", "falsy", "equals", "not_equals"]);
const COMPUTED_OP_SET: ReadonlySet<string> = new Set<GenUiComputedOp>(["count", "sum", "join", "not", "equals", "gt", "lt"]);

export type GenUiParseResult =
  | { readonly ok: true; readonly spec: GenUiCardSpec }
  | { readonly ok: false; readonly code: string; readonly message: string; readonly incomplete?: boolean };

interface ValidationFailure {
  readonly code: string;
  readonly message: string;
}

export function isValidGenUiIdentifier(value: unknown): value is string {
  if (typeof value !== "string" || value.length === 0 || value.length > 64) return false;
  for (let i = 0; i < value.length; i += 1) {
    const c = value.charCodeAt(i);
    const ok =
      (c >= 48 && c <= 57) ||
      (c >= 65 && c <= 90) ||
      (c >= 97 && c <= 122) ||
      c === 95 ||
      c === 45 ||
      c === 46;
    if (!ok) return false;
  }
  return !FORBIDDEN_KEYS.has(asciiLower(value));
}

function assertIdentifier(field: string, value: unknown): string {
  if (typeof value !== "string" || value.length === 0 || value.length > 64) {
    fail("invalid_identifier", `${field} must be 1..=64 ASCII characters`);
  }
  if (FORBIDDEN_KEYS.has(asciiLower(value))) {
    fail("forbidden_key", `${field} uses a forbidden key`);
  }
  if (!isValidGenUiIdentifier(value)) {
    fail("invalid_identifier", `${field} contains disallowed characters`);
  }
  return value;
}

/** ASCII-only lowercasing, like Rust's `to_ascii_lowercase` (no Unicode case folding: U+0130 and U+212A stay). */
function asciiLower(value: string): string {
  return value.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
}

/** Unicode scalar values, like Rust's `chars().count()` (an emoji is one, not two UTF-16 units). */
function charCount(value: string): number {
  let count = 0;
  for (const _ of value) count += 1;
  return count;
}

/** Unicode White_Space: exactly Rust's `char::is_whitespace`, listed so no engine's regex `\s` applies. */
const UNICODE_WHITE_SPACE: ReadonlySet<number> = new Set([
  0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x20, 0x85, 0xa0, 0x1680, 0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005,
  0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000,
]);

/** A scalar after which `//` starts a protocol-relative URL: White_Space, U+FEFF and `( " ' =`. */
function isProtocolRelativeBoundary(cp: number): boolean {
  return UNICODE_WHITE_SPACE.has(cp) || cp === 0xfeff || cp === 0x28 || cp === 0x22 || cp === 0x27 || cp === 0x3d;
}

/** ASCII alphanumerics and `.`, `-`, `[`, `]`, `:` (Rust's host token characters). */
function isAsciiHostChar(cp: number): boolean {
  return (
    (cp >= 0x30 && cp <= 0x39) ||
    (cp >= 0x41 && cp <= 0x5a) ||
    (cp >= 0x61 && cp <= 0x7a) ||
    cp === 0x2e ||
    cp === 0x2d ||
    cp === 0x5b ||
    cp === 0x5d ||
    cp === 0x3a
  );
}

/** A dot, or a full stop that hostnames treat as a dot (U+3002, U+FF0E, U+FF61). */
function isHostDot(cp: number): boolean {
  return cp === 0x2e || cp === 0x3002 || cp === 0xff0e || cp === 0xff61;
}

/**
 * Same scan as Rust `has_protocol_relative_url` (crates/goat2-contracts/src/genui/validate.rs). After
 * a boundary `//`, the ASCII host token is refused when it has a dot or is `localhost`, starts with
 * `localhost:` or `[::1]`. The wider token that also takes non-ASCII scalars (up to White_Space) is
 * refused when it has a non-ASCII scalar and a dot: there is no IDNA mapping here.
 */
function hasProtocolRelativeUrl(lower: string): boolean {
  const cps = Array.from(lower, (c) => c.codePointAt(0) ?? 0);
  for (let i = 0; i < cps.length; i += 1) {
    if (cps[i] !== 0x2f || cps[i + 1] !== 0x2f) continue;
    if (i > 0 && !isProtocolRelativeBoundary(cps[i - 1] ?? 0)) continue;
    let end = i + 2;
    while (end < cps.length && isAsciiHostChar(cps[end] ?? 0)) end += 1;
    const host = String.fromCodePoint(...cps.slice(i + 2, end));
    if (
      host.length > 0 &&
      (host.includes(".") || host === "localhost" || host.startsWith("localhost:") || host.startsWith("[::1]"))
    ) {
      return true;
    }
    let nonAscii = false;
    let dot = false;
    for (let j = i + 2; j < cps.length; j += 1) {
      const cp = cps[j] ?? 0;
      if (!isAsciiHostChar(cp) && (cp < 0x80 || UNICODE_WHITE_SPACE.has(cp))) break;
      if (cp >= 0x80) nonAscii = true;
      if (isHostDot(cp)) dot = true;
    }
    if (nonAscii && dot) return true;
  }
  return false;
}

function assertSafeText(field: string, value: unknown): string {
  if (typeof value !== "string") fail("invalid_string", `${field} must be a string`);
  if (charCount(value) > MAX_STRING_CHARS) fail("string_too_long", `${field} exceeds ${MAX_STRING_CHARS} chars`);
  if (value.includes("\0")) fail("invalid_control_char", `${field} contains NUL byte`);
  const lower = asciiLower(value);
  for (const marker of EGRESS_AND_SCRIPT_MARKERS) {
    if (lower.includes(marker)) {
      fail("egress_or_script_blocked", `${field} contains disallowed token ${marker}`);
    }
  }
  if (hasProtocolRelativeUrl(lower)) {
    fail("egress_or_script_blocked", `${field} contains protocol-relative URL marker`);
  }
  return value;
}

function optionalSafeText(field: string, value: unknown): string | undefined {
  if (value === undefined || value === null) return undefined;
  return assertSafeText(field, value);
}

function optionalBool(field: string, value: unknown): boolean | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "boolean") fail("invalid_boolean", `${field} must be boolean`);
  return value;
}

function optionalEnum<T extends string>(field: string, value: unknown, allowed: ReadonlySet<string>): T | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "string" || !allowed.has(value)) fail("invalid_enum", `${field} has invalid value`);
  return value as T;
}

/** Validates that a workspace-relative path for `open_file` has no traversal, scheme, or drive prefix. */
export function validateGenUiRelativePath(raw: unknown): string {
  if (typeof raw !== "string" || raw.length === 0 || new TextEncoder().encode(raw).byteLength > 512) {
    fail("invalid_path", "relativePath must be 1..=512 bytes");
  }
  for (let i = 0; i < raw.length; i += 1) {
    const code = raw.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) fail("invalid_path", "relativePath contains control characters");
  }
  const normalized = raw.replaceAll("\\", "/");
  const lower = asciiLower(normalized);
  if (
    normalized.startsWith("/") ||
    normalized.startsWith("//") ||
    lower.startsWith("file:") ||
    // U+212A (Kelvin sign) counts as k, as Unicode lowercasing made it: same as Rust has_uri_scheme.
    /^[a-z\u212a][a-z0-9+.\-\u212a]*:/.test(lower) ||
    lower.includes("%2e") ||
    lower.includes("%2f") ||
    lower.includes("%5c")
  ) {
    fail("unsafe_path", "relativePath must be workspace-relative");
  }
  // "~" and "~user" expand to a home folder in file viewers: never workspace-relative.
  if (normalized.startsWith("~")) {
    fail("unsafe_path", "relativePath cannot start with ~");
  }
  if (normalized.length >= 2 && /^[A-Za-z]:/.test(normalized)) {
    fail("unsafe_path", "relativePath cannot specify a drive letter");
  }
  const segments = normalized.split("/");
  for (const segment of segments) {
    if (segment.length === 0 || segment === "." || segment === "..") {
      fail("unsafe_path", "relativePath cannot contain empty, `.`, or `..` segments");
    }
  }
  return normalized;
}

function parseStateValue(field: string, value: unknown): GenUiStateValue {
  if (value === null) return null;
  if (typeof value === "boolean") return value;
  if (typeof value === "number") {
    if (!Number.isFinite(value)) fail("invalid_number", `${field} must be finite`);
    return value;
  }
  if (typeof value === "string") return assertSafeText(field, value);
  if (Array.isArray(value)) {
    if (value.length > MAX_COLLECTION_ITEMS) fail("collection_too_large", `${field} exceeds limit`);
    return value.map((entry, idx) => assertSafeText(`${field}[${idx}]`, entry));
  }
  fail("invalid_state_value", `${field} must be null, boolean, number, string, or string[]`);
}

function parseIntent(raw: unknown): GenUiIntent {
  if (!isPlainObject(raw)) fail("invalid_intent", "intent must be an object");
  const kind = raw["kind"];
  switch (kind) {
    case "send_prompt":
      return { kind, promptTemplate: assertSafeText("send_prompt.promptTemplate", raw["promptTemplate"]) };
    case "submit_form": {
      const fieldsRaw = raw["fields"];
      if (!Array.isArray(fieldsRaw) || fieldsRaw.length > MAX_STATE_ENTRIES) {
        fail("invalid_intent", "submit_form.fields must be an array within bounds");
      }
      const title = optionalSafeText("submit_form.title", raw["title"]);
      return {
        kind,
        ...(title !== undefined ? { title } : {}),
        fields: fieldsRaw.map((f, i) => assertIdentifier(`submit_form.fields[${i}]`, f)),
      };
    }
    case "set_state":
      return {
        kind,
        stateKey: assertIdentifier("set_state.stateKey", raw["stateKey"]),
        value: parseStateValue("set_state.value", raw["value"]),
      };
    case "reset_state":
      return { kind };
    case "copy_text":
      return { kind, textTemplate: assertSafeText("copy_text.textTemplate", raw["textTemplate"]) };
    case "open_file": {
      const relativePath = validateGenUiRelativePath(raw["relativePath"]);
      const lineRaw = raw["line"];
      let line: number | undefined;
      if (lineRaw !== undefined && lineRaw !== null) {
        if (typeof lineRaw !== "number" || !Number.isInteger(lineRaw) || lineRaw < 1 || lineRaw > 1_000_000) {
          fail("invalid_line", "open_file.line must be a positive integer");
        }
        line = lineRaw;
      }
      return { kind, relativePath, ...(line !== undefined ? { line } : {}) };
    }
    case "run_command_proposal": {
      const rationale = optionalSafeText("run_command_proposal.rationale", raw["rationale"]);
      return {
        kind,
        commandTemplate: assertSafeText("run_command_proposal.commandTemplate", raw["commandTemplate"]),
        ...(rationale !== undefined ? { rationale } : {}),
      };
    }
    case "dismiss":
      return { kind };
    default:
      fail("unknown_intent_kind", `unsupported intent kind: ${String(kind)}`);
  }
}

function parseBinding(raw: unknown): GenUiStateBinding {
  if (!isPlainObject(raw)) fail("invalid_binding", "binding must be an object");
  const kind = raw["kind"];
  switch (kind) {
    case "value": {
      const defaultValue = raw["defaultValue"] != null ? parseStateValue("binding.defaultValue", raw["defaultValue"]) : undefined;
      return {
        kind,
        nodeId: assertIdentifier("binding.nodeId", raw["nodeId"]),
        stateKey: assertIdentifier("binding.stateKey", raw["stateKey"]),
        ...(defaultValue !== undefined ? { defaultValue } : {}),
      };
    }
    case "visibility":
    case "disabled": {
      const op = optionalEnum<GenUiConditionOp>("binding.op", raw["op"], CONDITION_OP_SET);
      if (op === undefined) fail("invalid_binding", "condition binding requires op");
      const compareTo = raw["compareTo"] != null ? parseStateValue("binding.compareTo", raw["compareTo"]) : undefined;
      return {
        kind,
        nodeId: assertIdentifier("binding.nodeId", raw["nodeId"]),
        stateKey: assertIdentifier("binding.stateKey", raw["stateKey"]),
        op,
        ...(compareTo !== undefined ? { compareTo } : {}),
      };
    }
    case "text_template":
      return {
        kind,
        nodeId: assertIdentifier("binding.nodeId", raw["nodeId"]),
        template: assertSafeText("binding.template", raw["template"]),
      };
    case "computed": {
      const op = optionalEnum<GenUiComputedOp>("binding.op", raw["op"], COMPUTED_OP_SET);
      if (op === undefined) fail("invalid_binding", "computed binding requires op");
      const srcRaw = raw["sourceKeys"];
      if (!Array.isArray(srcRaw) || srcRaw.length === 0 || srcRaw.length > 16) {
        fail("invalid_computed_sources", "computed.sourceKeys must contain 1..=16 keys");
      }
      const separator = optionalSafeText("binding.separator", raw["separator"]);
      return {
        kind,
        targetKey: assertIdentifier("binding.targetKey", raw["targetKey"]),
        op,
        sourceKeys: srcRaw.map((k, i) => assertIdentifier(`binding.sourceKeys[${i}]`, k)),
        ...(separator !== undefined ? { separator } : {}),
      };
    }
    default:
      fail("unknown_binding_kind", `unsupported binding kind: ${String(kind)}`);
  }
}

function parseSelectOptions(raw: unknown): GenUiSelectOption[] {
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > MAX_COLLECTION_ITEMS) {
    fail("invalid_options", "options must contain 1..=100 items");
  }
  const options = raw.map((entry, idx) => {
    if (!isPlainObject(entry)) fail("invalid_options", `option[${idx}] must be an object`);
    const description = optionalSafeText(`option[${idx}].description`, entry["description"]);
    return {
      value: assertSafeText(`option[${idx}].value`, entry["value"]),
      label: assertSafeText(`option[${idx}].label`, entry["label"]),
      ...(description !== undefined ? { description } : {}),
    };
  });
  return uniqueBy("duplicate_option_value", "option.value", options, (option) => option.value);
}

function parseTabs(raw: unknown, parseChildren: (list: unknown) => GenUiNode[]): GenUiTabItem[] {
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > 12) {
    fail("invalid_tabs", "tabs must contain 1..=12 tab items");
  }
  const tabs = raw.map((entry, idx) => {
    if (!isPlainObject(entry)) fail("invalid_tabs", `tabs[${idx}] must be an object`);
    return {
      id: assertIdentifier(`tabs[${idx}].id`, entry["id"]),
      label: assertSafeText(`tabs[${idx}].label`, entry["label"]),
      children: parseChildren(entry["children"]),
    };
  });
  return uniqueBy("duplicate_tab_id", "tab.id", tabs, (tab) => tab.id);
}

function parseNode(
  raw: unknown,
  depth: number,
  counter: { count: number },
  intents: ReadonlyMap<string, GenUiIntent>,
): GenUiNode {
  if (depth > MAX_DEPTH) fail("max_depth_exceeded", `node depth exceeds ${MAX_DEPTH}`);
  counter.count += 1;
  if (counter.count > MAX_NODES) fail("max_nodes_exceeded", `node count exceeds ${MAX_NODES}`);
  if (!isPlainObject(raw)) fail("invalid_node", "node must be an object");
  const id = assertIdentifier("node.id", raw["id"]);
  const type = raw["type"];

  const parseChildren = (list: unknown): GenUiNode[] => {
    if (!Array.isArray(list)) fail("invalid_children", `node ${id} requires children array`);
    const children = list.map((child) => parseNode(child, depth + 1, counter, intents));
    return uniqueBy("duplicate_node_id", "node.id", children, (child) => child.id);
  };

  switch (type) {
    case "stack": {
      const direction = optionalEnum<GenUiDirection>("stack.direction", raw["direction"], DIRECTION_SET);
      const gap = optionalEnum<GenUiSpacing>("stack.gap", raw["gap"], SPACING_SET);
      const align = optionalEnum<GenUiAlign>("stack.align", raw["align"], ALIGN_SET);
      const justify = optionalEnum<GenUiJustify>("stack.justify", raw["justify"], JUSTIFY_SET);
      const wrap = optionalBool("stack.wrap", raw["wrap"]);
      return {
        type,
        id,
        ...(direction !== undefined ? { direction } : {}),
        ...(gap !== undefined ? { gap } : {}),
        ...(align !== undefined ? { align } : {}),
        ...(justify !== undefined ? { justify } : {}),
        ...(wrap !== undefined ? { wrap } : {}),
        children: parseChildren(raw["children"]),
      };
    }
    case "grid": {
      const cols = raw["columns"];
      if (typeof cols !== "number" || !Number.isInteger(cols) || cols < 1 || cols > 4) {
        fail("invalid_grid_columns", "grid.columns must be integer 1..=4");
      }
      const gap = optionalEnum<GenUiSpacing>("grid.gap", raw["gap"], SPACING_SET);
      return { type, id, columns: cols, ...(gap !== undefined ? { gap } : {}), children: parseChildren(raw["children"]) };
    }
    case "section": {
      const collapsible = optionalBool("section.collapsible", raw["collapsible"]);
      const defaultCollapsed = optionalBool("section.defaultCollapsed", raw["defaultCollapsed"]);
      return {
        type,
        id,
        title: assertSafeText("section.title", raw["title"]),
        ...(collapsible !== undefined ? { collapsible } : {}),
        ...(defaultCollapsed !== undefined ? { defaultCollapsed } : {}),
        children: parseChildren(raw["children"]),
      };
    }
    case "divider": {
      const label = optionalSafeText("divider.label", raw["label"]);
      return { type, id, ...(label !== undefined ? { label } : {}) };
    }
    case "spacer": {
      const size = optionalEnum<GenUiSpacing>("spacer.size", raw["size"], SPACING_SET);
      return { type, id, ...(size !== undefined ? { size } : {}) };
    }
    case "tabs": {
      const stateKey = raw["stateKey"] != null ? assertIdentifier("tabs.stateKey", raw["stateKey"]) : undefined;
      const tabs = parseTabs(raw["tabs"], parseChildren);
      return { type, id, ...(stateKey !== undefined ? { stateKey } : {}), tabs };
    }
    case "heading": {
      const levelRaw = raw["level"];
      let level: number | undefined;
      if (levelRaw !== undefined && levelRaw !== null) {
        if (typeof levelRaw !== "number" || !Number.isInteger(levelRaw) || levelRaw < 1 || levelRaw > 3) {
          fail("invalid_heading_level", "heading.level must be 1..=3");
        }
        level = levelRaw;
      }
      return { type, id, text: assertSafeText("heading.text", raw["text"]), ...(level !== undefined ? { level } : {}) };
    }
    case "text": {
      const style = optionalEnum<GenUiTextStyle>("text.style", raw["style"], TEXT_STYLE_SET);
      const tone = optionalEnum<GenUiTone>("text.tone", raw["tone"], TONE_SET);
      return {
        type,
        id,
        text: assertSafeText("text.text", raw["text"]),
        ...(style !== undefined ? { style } : {}),
        ...(tone !== undefined ? { tone } : {}),
      };
    }
    case "badge": {
      const tone = optionalEnum<GenUiTone>("badge.tone", raw["tone"], TONE_SET);
      return { type, id, label: assertSafeText("badge.label", raw["label"]), ...(tone !== undefined ? { tone } : {}) };
    }
    case "metric": {
      const delta = optionalSafeText("metric.delta", raw["delta"]);
      const unit = optionalSafeText("metric.unit", raw["unit"]);
      return {
        type,
        id,
        label: assertSafeText("metric.label", raw["label"]),
        value: assertSafeText("metric.value", raw["value"]),
        ...(delta !== undefined ? { delta } : {}),
        ...(unit !== undefined ? { unit } : {}),
      };
    }
    case "key_value": {
      const itemsRaw = raw["items"];
      if (!Array.isArray(itemsRaw) || itemsRaw.length > MAX_COLLECTION_ITEMS) {
        fail("collection_too_large", "key_value.items exceeds limit");
      }
      const items: GenUiKeyValueItem[] = itemsRaw.map((entry, idx) => {
        if (!isPlainObject(entry)) fail("invalid_node", `key_value.items[${idx}] must be an object`);
        const mono = optionalBool(`key_value.items[${idx}].mono`, entry["mono"]);
        return {
          key: assertSafeText(`key_value.items[${idx}].key`, entry["key"]),
          value: assertSafeText(`key_value.items[${idx}].value`, entry["value"]),
          ...(mono !== undefined ? { mono } : {}),
        };
      });
      return { type, id, items };
    }
    case "table": {
      const colsRaw = raw["columns"];
      const rowsRaw = raw["rows"];
      if (!Array.isArray(colsRaw) || colsRaw.length === 0 || colsRaw.length > 12) {
        fail("invalid_table_columns", "table.columns must contain 1..=12 entries");
      }
      if (!Array.isArray(rowsRaw) || rowsRaw.length > MAX_COLLECTION_ITEMS) {
        fail("collection_too_large", "table.rows exceeds limit");
      }
      const caption = optionalSafeText("table.caption", raw["caption"]);
      const columns: GenUiTableColumn[] = colsRaw.map((col, idx) => {
        if (!isPlainObject(col)) fail("invalid_table_columns", `table.columns[${idx}] must be an object`);
        const align = optionalEnum<GenUiAlign>(`table.columns[${idx}].align`, col["align"], ALIGN_SET);
        const numeric = optionalBool(`table.columns[${idx}].numeric`, col["numeric"]);
        return {
          key: assertIdentifier(`table.columns[${idx}].key`, col["key"]),
          label: assertSafeText(`table.columns[${idx}].label`, col["label"]),
          ...(align !== undefined ? { align } : {}),
          ...(numeric !== undefined ? { numeric } : {}),
        };
      });
      uniqueBy("duplicate_column_key", "table.column.key", columns, (column) => column.key);
      const rows: string[][] = rowsRaw.map((row, rIdx) => {
        if (!Array.isArray(row) || row.length > columns.length) {
          fail("invalid_table_row", `table.rows[${rIdx}] invalid length`);
        }
        return row.map((cell, cIdx) => assertSafeText(`table.rows[${rIdx}][${cIdx}]`, cell));
      });
      return { type, id, columns, rows, ...(caption !== undefined ? { caption } : {}) };
    }
    case "code": {
      const language = raw["language"] != null ? assertIdentifier("code.language", raw["language"]) : undefined;
      const copyable = optionalBool("code.copyable", raw["copyable"]);
      return {
        type,
        id,
        code: assertSafeText("code.code", raw["code"]),
        ...(language !== undefined ? { language } : {}),
        ...(copyable !== undefined ? { copyable } : {}),
      };
    }
    case "progress": {
      const value = raw["value"];
      if (typeof value !== "number" || !Number.isFinite(value) || value < 0) {
        fail("invalid_progress", "progress.value must be finite >= 0");
      }
      const maxRaw = raw["max"];
      let max: number | undefined;
      if (maxRaw !== undefined && maxRaw !== null) {
        if (typeof maxRaw !== "number" || !Number.isFinite(maxRaw) || maxRaw <= 0) {
          fail("invalid_progress", "progress.max must be finite > 0");
        }
        max = maxRaw;
      }
      const label = optionalSafeText("progress.label", raw["label"]);
      return { type, id, value, ...(max !== undefined ? { max } : {}), ...(label !== undefined ? { label } : {}) };
    }
    case "callout": {
      const title = optionalSafeText("callout.title", raw["title"]);
      const tone = optionalEnum<GenUiTone>("callout.tone", raw["tone"], TONE_SET);
      return {
        type,
        id,
        ...(title !== undefined ? { title } : {}),
        body: assertSafeText("callout.body", raw["body"]),
        ...(tone !== undefined ? { tone } : {}),
      };
    }
    case "list": {
      const style = optionalEnum<GenUiListStyle>("list.style", raw["style"], LIST_STYLE_SET);
      const itemsRaw = raw["items"];
      if (!Array.isArray(itemsRaw) || itemsRaw.length > MAX_COLLECTION_ITEMS) {
        fail("collection_too_large", "list.items exceeds limit");
      }
      const items: GenUiListItem[] = itemsRaw.map((entry, idx) => {
        if (!isPlainObject(entry)) fail("invalid_node", `list.items[${idx}] must be an object`);
        const checked = optionalBool(`list.items[${idx}].checked`, entry["checked"]);
        return {
          text: assertSafeText(`list.items[${idx}].text`, entry["text"]),
          ...(checked !== undefined ? { checked } : {}),
        };
      });
      return { type, id, ...(style !== undefined ? { style } : {}), items };
    }
    case "button": {
      const intentId = assertIdentifier("button.intentId", raw["intentId"]);
      if (!intents.has(intentId)) fail("unknown_intent", `button ${id} references unknown intent ${intentId}`);
      const variant = optionalEnum<GenUiButtonVariant>("button.variant", raw["variant"], BUTTON_VARIANT_SET);
      const disabled = optionalBool("button.disabled", raw["disabled"]);
      return {
        type,
        id,
        label: assertSafeText("button.label", raw["label"]),
        intentId,
        ...(variant !== undefined ? { variant } : {}),
        ...(disabled !== undefined ? { disabled } : {}),
      };
    }
    case "text_input": {
      const placeholder = optionalSafeText("text_input.placeholder", raw["placeholder"]);
      const multiline = optionalBool("text_input.multiline", raw["multiline"]);
      const submitIntentId =
        raw["submitIntentId"] != null ? assertIdentifier("text_input.submitIntentId", raw["submitIntentId"]) : undefined;
      if (submitIntentId !== undefined && !intents.has(submitIntentId)) {
        fail("unknown_intent", `text_input ${id} references unknown intent ${submitIntentId}`);
      }
      return {
        type,
        id,
        label: assertSafeText("text_input.label", raw["label"]),
        stateKey: assertIdentifier("text_input.stateKey", raw["stateKey"]),
        ...(placeholder !== undefined ? { placeholder } : {}),
        ...(multiline !== undefined ? { multiline } : {}),
        ...(submitIntentId !== undefined ? { submitIntentId } : {}),
      };
    }
    case "select":
      return {
        type,
        id,
        label: assertSafeText("select.label", raw["label"]),
        stateKey: assertIdentifier("select.stateKey", raw["stateKey"]),
        options: parseSelectOptions(raw["options"]),
      };
    case "toggle": {
      const description = optionalSafeText("toggle.description", raw["description"]);
      return {
        type,
        id,
        label: assertSafeText("toggle.label", raw["label"]),
        stateKey: assertIdentifier("toggle.stateKey", raw["stateKey"]),
        ...(description !== undefined ? { description } : {}),
      };
    }
    case "slider": {
      const min = raw["min"];
      const max = raw["max"];
      if (typeof min !== "number" || typeof max !== "number" || !Number.isFinite(min) || !Number.isFinite(max) || min >= max) {
        fail("invalid_slider_range", "slider requires finite min < max");
      }
      const stepRaw = raw["step"];
      let step: number | undefined;
      if (stepRaw !== undefined && stepRaw !== null) {
        if (typeof stepRaw !== "number" || !Number.isFinite(stepRaw) || stepRaw <= 0) {
          fail("invalid_slider_step", "slider.step must be finite > 0");
        }
        step = stepRaw;
      }
      const unit = optionalSafeText("slider.unit", raw["unit"]);
      return {
        type,
        id,
        label: assertSafeText("slider.label", raw["label"]),
        stateKey: assertIdentifier("slider.stateKey", raw["stateKey"]),
        min,
        max,
        ...(step !== undefined ? { step } : {}),
        ...(unit !== undefined ? { unit } : {}),
      };
    }
    case "radio_group":
      return {
        type,
        id,
        label: assertSafeText("radio_group.label", raw["label"]),
        stateKey: assertIdentifier("radio_group.stateKey", raw["stateKey"]),
        options: parseSelectOptions(raw["options"]),
      };
    default:
      fail("unknown_node_type", `unsupported node type: ${String(type)}`);
  }
}

/** Parses and strictly validates a declarative GenUI interactive card JSON payload (zero-egress, CSP-safe). */
export function parseGenUiCard(raw: string, options?: { readonly streaming?: boolean }): GenUiParseResult {
  if (new TextEncoder().encode(raw).byteLength > MAX_CARD_BYTES) {
    return { ok: false, code: "payload_too_large", message: `card exceeds ${MAX_CARD_BYTES} UTF-8 bytes` };
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return { ok: false, code: "empty", message: "empty card payload", ...(options?.streaming ? { incomplete: true } : {}) };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch (err) {
    return {
      ok: false,
      code: "invalid_json",
      message: err instanceof Error ? err.message : "invalid JSON",
      ...(options?.streaming ? { incomplete: true } : {}),
    };
  }
  try {
    if (!isPlainObject(parsed)) fail("invalid_root", "card must be a JSON object");
    const version = parsed["version"];
    if (version !== GENUI_PROTOCOL_VERSION) {
      fail("unsupported_version", `expected version ${GENUI_PROTOCOL_VERSION}`);
    }
    const cardId = assertIdentifier("cardId", parsed["cardId"]);
    const title = optionalSafeText("title", parsed["title"]);
    const subtitle = optionalSafeText("subtitle", parsed["subtitle"]);
    const dismissible = optionalBool("dismissible", parsed["dismissible"]);

    const initialState: Record<string, GenUiStateValue> = Object.create(null) as Record<string, GenUiStateValue>;
    if (parsed["initialState"] != null) {
      if (!isPlainObject(parsed["initialState"])) fail("invalid_state", "initialState must be an object");
      const entries = Object.entries(parsed["initialState"]);
      if (entries.length > MAX_STATE_ENTRIES) fail("too_many_state_entries", "initialState exceeds limit");
      for (const [k, v] of entries) {
        const safeKey = assertIdentifier("initialState.key", k);
        initialState[safeKey] = parseStateValue(`initialState.${safeKey}`, v);
      }
    }

    const intentMap = new Map<string, GenUiIntent>();
    const intents: Record<string, GenUiIntent> = Object.create(null) as Record<string, GenUiIntent>;
    if (parsed["intents"] != null) {
      if (!isPlainObject(parsed["intents"])) fail("invalid_intents", "intents must be an object");
      const entries = Object.entries(parsed["intents"]);
      if (entries.length > MAX_INTENTS) fail("too_many_intents", "intents exceeds limit");
      for (const [k, v] of entries) {
        const safeId = assertIdentifier("intent.id", k);
        const intent = parseIntent(v);
        intentMap.set(safeId, intent);
        intents[safeId] = intent;
      }
    }

    const bindings: GenUiStateBinding[] = [];
    if (parsed["bindings"] != null) {
      if (!Array.isArray(parsed["bindings"]) || parsed["bindings"].length > MAX_BINDINGS) {
        fail("too_many_bindings", "bindings must be an array within bounds");
      }
      for (const b of parsed["bindings"]) bindings.push(parseBinding(b));
    }

    const counter = { count: 0 };
    const root = parseNode(parsed["root"], 1, counter, intentMap);

    return {
      ok: true,
      spec: {
        version,
        cardId,
        ...(title !== undefined ? { title } : {}),
        ...(subtitle !== undefined ? { subtitle } : {}),
        root,
        initialState,
        bindings,
        intents,
        ...(dismissible !== undefined ? { dismissible } : {}),
      },
    };
  } catch (err) {
    if (err instanceof GenUiReject) {
      const failure: ValidationFailure = { code: err.code, message: err.message };
      return { ok: false, code: failure.code, message: failure.message };
    }
    return { ok: false, code: "validation_error", message: err instanceof Error ? err.message : String(err) };
  }
}

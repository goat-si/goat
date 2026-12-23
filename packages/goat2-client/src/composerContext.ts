// Parity-Pair: crates/goat2-client-core/src/composer_subagent/context_serializer.rs
// Field rules for the composer context records a client sends with a message (`@tab`, `@app`, `@window`,
// `@thread`; the `ComposerContextRecord` wire contract in @goat2/contracts-rs). Shared by the web composer
// (apps/web/src/composer/composerContextRecords.ts) and the phone's send path
// (packages/client-runtime/src/goat2/commandMethod.ts), so a record the host gets has the same limits from
// either client.
import type { ComposerContextRecord } from "@goat2/contracts-rs";

/** Most context records one message carries. */
export const MAX_COMPOSER_CONTEXT_RECORDS = 32;
/** Longest mention id, in UTF-16 code units. */
export const MAX_CONTEXT_MENTION_ID_CHARS = 128;
/** Longest display label (title, app or window name), in code points; longer labels are cut. */
export const MAX_CONTEXT_LABEL_CHARS = 200;
/** Longest identifying field (ids, urls), in code points; a longer field is refused, never cut. */
export const MAX_CONTEXT_FIELD_CHARS = 2048;
/** Characters a mention id may use. */
export const CONTEXT_MENTION_ID_PATTERN = /^[A-Za-z0-9_-]+$/;

/** Drops C0 controls, DEL and C1 controls. */
export function stripControlChars(value: string): string {
  const parts: string[] = [];
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) continue;
    parts.push(value[i] ?? "");
  }
  return parts.join("");
}

/** Keeps at most `maxChars` code points, so a surrogate pair is never split. */
export function truncateCodePoints(value: string, maxChars: number): string {
  const codePoints = Array.from(value);
  return codePoints.length <= maxChars ? value : codePoints.slice(0, maxChars).join("");
}

/**
 * A display label on one line: line breaks and tabs become spaces, controls go, runs of whitespace collapse, and
 * the result is cut to `MAX_CONTEXT_LABEL_CHARS` code points. Undefined for a non-string or a blank label.
 */
export function sanitizeContextLabel(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const cleaned = stripControlChars(raw.replace(/[\r\n\t]+/g, " "))
    .replace(/\s+/g, " ")
    .trim();
  return cleaned.length > 0 ? truncateCodePoints(cleaned, MAX_CONTEXT_LABEL_CHARS) : undefined;
}

/**
 * An identifying field (id, url): controls go and the ends are trimmed. Undefined for a non-string, a blank field or
 * one longer than `MAX_CONTEXT_FIELD_CHARS` code points (a cut id would name another target).
 */
export function sanitizeContextField(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const cleaned = stripControlChars(raw).trim();
  if (cleaned.length === 0 || Array.from(cleaned).length > MAX_CONTEXT_FIELD_CHARS) return undefined;
  return cleaned;
}

/** True when `records` include at least one remote `@thread` mention (`machine` present): an older host without
 * host_status.remoteThreadContext would strip its machine. */
export function hasRemoteThreadContextRecord(records: ReadonlyArray<ComposerContextRecord> | null | undefined): boolean {
  if (!records || records.length === 0) return false;
  return records.some((record) => record.kind === "thread" && Boolean(record.machine));
}

/** The machines a message's remote `@thread` mentions point at, as person-facing labels (the machine name, else its
 * node id), deduplicated in mention order: the names a refusal lists when the host lacks remoteThreadContext. */
export function remoteThreadContextMachineNames(records: ReadonlyArray<ComposerContextRecord>): string[] {
  const seen = new Set<string>();
  const names: string[] = [];
  for (const record of records) {
    if (record.kind !== "thread" || !record.machine) continue;
    const label = record.machine.name.trim() || record.machine.nodeId;
    if (!seen.has(label)) {
      seen.add(label);
      names.push(label);
    }
  }
  return names;
}

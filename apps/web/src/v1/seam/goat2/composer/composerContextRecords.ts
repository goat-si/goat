// Structured composer context records (S4-03):
// Extracts, merges, validates, and prunes `@tab`, `@app`, `@window`, and `@thread` context records
// using the generated `ComposerContextRecord` wire contract from `@goat2/contracts-rs`.
// Intentionally pure TypeScript with zero React hooks so it can run from TipTap docs,
// Markdown fallbacks, draft persistence, and submit pipelines alike.
import type { ComposerContextRecord, MachineRef } from "@goat2/contracts-rs";
import { safeDecodeURIComponent } from "../../../packages/shared/src/markdownLinks.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import {
  encodeReadableLinkUrl,
  formatTabChipMarkdown,
  unescapeReadableLinkLabel,
} from "./composerChipNodes.tsx";

export const MAX_COMPOSER_CONTEXT_RECORDS = 32;
export const MAX_CONTEXT_ID_CHARS = 128;
export const MAX_CONTEXT_LABEL_CHARS = 200;
export const MAX_CONTEXT_FIELD_CHARS = 2048;

export interface ComposerTabSidecar {
  readonly tabId: string;
  readonly title: string;
  readonly url: string;
  readonly mentionId?: string;
  readonly environmentId?: string;
  readonly browserInstanceId?: string;
}

export interface ProseMirrorNodeLike {
  readonly type?: { readonly name: string } | string;
  readonly attrs?: Readonly<Record<string, unknown>> | null;
  readonly descendants?: (callback: (node: ProseMirrorNodeLike) => boolean | void) => void;
  readonly content?: ReadonlyArray<ProseMirrorNodeLike> | unknown;
}

export type TabContextRecord = Extract<ComposerContextRecord, { readonly kind: "tab" }>;

const MENTION_ID_PATTERN = /^[A-Za-z0-9_-]+$/;
const MACHINE_NODE_ID_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const MAX_MACHINE_REF_CHARS = 256;
const INLINE_CODE_SPAN_PATTERN = /(`[^`\n]+`)/g;
const MARKDOWN_LINK_PATTERN = /(?<!!)\[((?:\\.|[^\]\n])+?)\]\(([^\s)\n]+)\)/g;
const WHITESPACE_CONTROL_PATTERN = /[\r\n\t]+/g;

function stripControlChars(value: string): string {
  let out = "";
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
      continue;
    }
    out += value[i];
  }
  return out;
}

function truncateCodePoints(value: string, maxChars: number): string {
  const codePoints = Array.from(value);
  if (codePoints.length <= maxChars) return value;
  return codePoints.slice(0, maxChars).join("");
}

function isValidMentionId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_CONTEXT_ID_CHARS &&
    MENTION_ID_PATTERN.test(value)
  );
}

function sanitizeOptionalLabel(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const cleaned = stripControlChars(raw.replace(WHITESPACE_CONTROL_PATTERN, " "))
    .replace(/\s+/g, " ")
    .trim();
  if (cleaned.length === 0) return undefined;
  return truncateCodePoints(cleaned, MAX_CONTEXT_LABEL_CHARS);
}

function sanitizeRequiredField(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const cleaned = stripControlChars(raw).trim();
  if (cleaned.length === 0) return null;
  if (Array.from(cleaned).length > MAX_CONTEXT_FIELD_CHARS) return null;
  return cleaned;
}

function sanitizeOptionalField(raw: unknown): string | undefined {
  return sanitizeRequiredField(raw) ?? undefined;
}

function sanitizeMachineNodeId(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const cleaned = raw.trim();
  if (
    cleaned.length === 0 ||
    cleaned.length > MAX_MACHINE_REF_CHARS ||
    cleaned === GOAT2_ENVIRONMENT_ID ||
    !MACHINE_NODE_ID_PATTERN.test(cleaned)
  ) {
    return undefined;
  }
  return cleaned;
}

function sanitizeMachineName(raw: unknown, fallbackNodeId: string): string {
  if (typeof raw === "string") {
    const cleaned = stripControlChars(raw.replace(/[\u2028\u2029]/g, " ")).trim();
    if (cleaned.length > 0) {
      return cleaned.length <= MAX_MACHINE_REF_CHARS
        ? cleaned
        : cleaned.slice(0, MAX_MACHINE_REF_CHARS);
    }
  }
  return fallbackNodeId;
}

function sanitizeMachineRef(input: {
  readonly machine?: unknown;
  readonly host?: unknown;
  readonly machineName?: unknown;
}): MachineRef | undefined {
  if (input.machine !== null && typeof input.machine === "object") {
    const candidate = input.machine as Record<string, unknown>;
    const nodeId = sanitizeMachineNodeId(candidate.nodeId);
    if (!nodeId) return undefined;
    return { nodeId, name: sanitizeMachineName(candidate.name, nodeId) };
  }
  const nodeId = sanitizeMachineNodeId(input.host);
  if (!nodeId) return undefined;
  return { nodeId, name: sanitizeMachineName(input.machineName, nodeId) };
}

function isPullRequestTabId(tabId: string): boolean {
  return tabId.startsWith("pr-");
}

export function contextRecordTargetKey(record: ComposerContextRecord): string {
  switch (record.kind) {
    case "tab":
      return `tab:${record.tabId}`;
    case "app":
      return `app:${record.appBundleId}`;
    case "window":
      return `window:${record.appBundleId}:${record.windowId}`;
    case "thread":
      return record.machine
        ? `thread:${record.machine.nodeId}:${record.threadId}`
        : `thread:${record.threadId}`;
  }
}

class RecordCollector {
  private readonly records: ComposerContextRecord[] = [];
  private readonly seenTargets = new Set<string>();
  private readonly usedMentionIds = new Set<string>();
  private readonly counters: Record<ComposerContextRecord["kind"], number> = {
    tab: 0,
    app: 0,
    window: 0,
    thread: 0,
  };

  private allocateMentionId(kind: ComposerContextRecord["kind"], preferred?: unknown): string {
    if (isValidMentionId(preferred) && !this.usedMentionIds.has(preferred)) {
      this.usedMentionIds.add(preferred);
      return preferred;
    }
    let nextId = "";
    do {
      this.counters[kind] += 1;
      nextId = `${kind}_${this.counters[kind]}`;
    } while (this.usedMentionIds.has(nextId));
    this.usedMentionIds.add(nextId);
    return nextId;
  }

  addTab(input: {
    readonly tabId: unknown;
    readonly title?: unknown;
    readonly url?: unknown;
    readonly environmentId?: unknown;
    readonly browserInstanceId?: unknown;
    readonly mentionId?: unknown;
    readonly isPullRequest?: unknown;
  }): void {
    if (this.records.length >= MAX_COMPOSER_CONTEXT_RECORDS) return;
    if (input.isPullRequest === true) return;
    const tabId = sanitizeRequiredField(input.tabId);
    if (!tabId || isPullRequestTabId(tabId)) return;
    const key = `tab:${tabId}`;
    if (this.seenTargets.has(key)) return;
    this.seenTargets.add(key);

    const mentionId = this.allocateMentionId("tab", input.mentionId);
    const title = sanitizeOptionalLabel(input.title);
    const url = sanitizeOptionalField(input.url);
    const environmentId = sanitizeOptionalField(input.environmentId);
    const browserInstanceId = sanitizeOptionalField(input.browserInstanceId);
    this.records.push({
      kind: "tab",
      mentionId,
      tabId,
      ...(title !== undefined ? { title } : {}),
      ...(url !== undefined ? { url } : {}),
      ...(environmentId !== undefined ? { environmentId } : {}),
      ...(browserInstanceId !== undefined ? { browserInstanceId } : {}),
    });
  }

  addApp(input: {
    readonly appBundleId: unknown;
    readonly name?: unknown;
    readonly mentionId?: unknown;
  }): void {
    if (this.records.length >= MAX_COMPOSER_CONTEXT_RECORDS) return;
    const appBundleId = sanitizeRequiredField(input.appBundleId);
    if (!appBundleId) return;
    const key = `app:${appBundleId}`;
    if (this.seenTargets.has(key)) return;
    this.seenTargets.add(key);

    const mentionId = this.allocateMentionId("app", input.mentionId);
    const name = sanitizeOptionalLabel(input.name);
    this.records.push({
      kind: "app",
      mentionId,
      appBundleId,
      ...(name !== undefined ? { name } : {}),
    });
  }

  addWindow(input: {
    readonly appBundleId: unknown;
    readonly windowId: unknown;
    readonly appName?: unknown;
    readonly windowTitle?: unknown;
    readonly mentionId?: unknown;
  }): void {
    if (this.records.length >= MAX_COMPOSER_CONTEXT_RECORDS) return;
    const appBundleId = sanitizeRequiredField(input.appBundleId);
    const windowId = sanitizeRequiredField(input.windowId);
    if (!appBundleId || !windowId) return;
    const key = `window:${appBundleId}:${windowId}`;
    if (this.seenTargets.has(key)) return;
    this.seenTargets.add(key);

    const mentionId = this.allocateMentionId("window", input.mentionId);
    const appName = sanitizeOptionalLabel(input.appName);
    const windowTitle = sanitizeOptionalLabel(input.windowTitle);
    this.records.push({
      kind: "window",
      mentionId,
      appBundleId,
      windowId,
      ...(appName !== undefined ? { appName } : {}),
      ...(windowTitle !== undefined ? { windowTitle } : {}),
    });
  }

  addThread(input: {
    readonly threadId: unknown;
    readonly title?: unknown;
    readonly mentionId?: unknown;
    readonly machine?: unknown;
    readonly host?: unknown;
    readonly machineName?: unknown;
  }): void {
    if (this.records.length >= MAX_COMPOSER_CONTEXT_RECORDS) return;
    const threadId = sanitizeRequiredField(input.threadId);
    if (!threadId) return;
    const machine = sanitizeMachineRef(input);
    const key = machine ? `thread:${machine.nodeId}:${threadId}` : `thread:${threadId}`;
    if (this.seenTargets.has(key)) return;
    this.seenTargets.add(key);

    const mentionId = this.allocateMentionId("thread", input.mentionId);
    const title = sanitizeOptionalLabel(input.title);
    this.records.push({
      kind: "thread",
      mentionId,
      threadId,
      ...(title !== undefined ? { title } : {}),
      ...(machine !== undefined ? { machine } : {}),
    });
  }

  addRecord(record: ComposerContextRecord): void {
    switch (record.kind) {
      case "tab":
        this.addTab(record);
        break;
      case "app":
        this.addApp(record);
        break;
      case "window":
        this.addWindow(record);
        break;
      case "thread":
        this.addThread(record);
        break;
    }
  }

  finish(): ComposerContextRecord[] {
    return this.records;
  }
}

function nodeTypeName(node: ProseMirrorNodeLike): string {
  if (typeof node.type === "string") return node.type;
  if (node.type && typeof node.type.name === "string") return node.type.name;
  return "";
}

/**
 * Walks a TipTap / ProseMirror document in document order and extracts structured context records
 * for real `@tab` (excluding PR chips), `@app`, `@window`, and `@thread` inline chip nodes.
 */
export function extractContextRecordsFromTipTapDoc(
  doc: ProseMirrorNodeLike | null | undefined,
): ComposerContextRecord[] {
  if (!doc) return [];
  const collector = new RecordCollector();

  const visitNode = (node: ProseMirrorNodeLike): void => {
    const type = nodeTypeName(node);
    const attrs = node.attrs;
    if (attrs) {
      if (type === "composer-tab") {
        collector.addTab({
          tabId: attrs.tabId,
          title: attrs.title,
          url: attrs.url,
          environmentId: attrs.environmentId,
          browserInstanceId: attrs.browserInstanceId,
          mentionId: attrs.mentionId,
          isPullRequest: attrs.isPullRequest,
        });
      } else if (type === "composer-app") {
        const windowId = sanitizeOptionalField(attrs.windowId);
        if (windowId !== undefined) {
          collector.addWindow({
            appBundleId: attrs.bundleId,
            windowId,
            appName: attrs.name,
            windowTitle: attrs.windowTitle,
            mentionId: attrs.mentionId,
          });
        } else {
          collector.addApp({
            appBundleId: attrs.bundleId,
            name: attrs.name,
            mentionId: attrs.mentionId,
          });
        }
      } else if (type === "composer-thread") {
        collector.addThread({
          threadId: attrs.threadId,
          title: attrs.title,
          mentionId: attrs.mentionId,
          machine: attrs.machine,
          host: attrs.host,
          machineName: attrs.machineName,
        });
      }
    }
  };

  if (typeof doc.descendants === "function") {
    doc.descendants((node) => {
      visitNode(node);
      return true;
    });
    return collector.finish();
  }

  const walkRecursive = (node: ProseMirrorNodeLike): void => {
    visitNode(node);
    if (Array.isArray(node.content)) {
      for (const child of node.content) {
        if (child && typeof child === "object") {
          walkRecursive(child as ProseMirrorNodeLike);
        }
      }
    }
  };
  walkRecursive(doc);
  return collector.finish();
}

/**
 * Checks whether a Markdown link `[rawLabel](href)` matches a saved `tab` context record.
 * Matches both exact `formatTabChipMarkdown` serialization and long-title (>200 chars) truncation.
 */
export function doesMarkdownLinkMatchTabRecord(
  rawLabel: string,
  href: string,
  fullMatch: string,
  tab: TabContextRecord,
): boolean {
  if (!tab.url) return false;
  if (formatTabChipMarkdown(tab.title ?? "", tab.url) === fullMatch) {
    return true;
  }
  if (encodeReadableLinkUrl(tab.url) !== href) {
    return false;
  }
  const normalizedLabel = sanitizeOptionalLabel(unescapeReadableLinkLabel(rawLabel));
  const expectedLabel = tab.title ?? sanitizeOptionalLabel(tab.url);
  return normalizedLabel !== undefined && normalizedLabel === expectedLabel;
}

/**
 * Finds the first saved `tab` record matching a Markdown link `[rawLabel](href)`.
 * Shared by `composerMarkdown.ts` (draft rehydration) and `extractContextRecordsFromMarkdown`.
 */
export function matchTabRecordForMarkdownLink(
  rawLabel: string,
  href: string,
  fullMatch: string,
  records?: ReadonlyArray<ComposerContextRecord>,
): TabContextRecord | null {
  if (!records || records.length === 0) return null;
  for (const record of records) {
    if (record.kind !== "tab") continue;
    if (isPullRequestTabId(record.tabId)) continue;
    if (doesMarkdownLinkMatchTabRecord(rawLabel, href, fullMatch, record)) {
      return record;
    }
  }
  return null;
}

interface MarkdownLinkToken {
  readonly rawLabel: string;
  readonly href: string;
  readonly fullMatch: string;
}

/** Scans Markdown links outside fenced code blocks and inline code spans. */
function scanMarkdownLinksOutsideCode(text: string): MarkdownLinkToken[] {
  if (text.length === 0) return [];
  const tokens: MarkdownLinkToken[] = [];
  const normalized = text.replace(/\r\n?/g, "\n");
  const lines = normalized.split("\n");

  const scanSegment = (segment: string): void => {
    MARKDOWN_LINK_PATTERN.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = MARKDOWN_LINK_PATTERN.exec(segment)) !== null) {
      if (match.index > 0 && segment[match.index - 1] === "!") {
        continue;
      }
      const rawLabel = match[1];
      const href = match[2];
      if (rawLabel !== undefined && href !== undefined) {
        tokens.push({ rawLabel, href, fullMatch: match[0] });
      }
    }
  };

  const scanLine = (line: string): void => {
    let cursor = 0;
    INLINE_CODE_SPAN_PATTERN.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = INLINE_CODE_SPAN_PATTERN.exec(line)) !== null) {
      if (match.index > cursor) {
        scanSegment(line.slice(cursor, match.index));
      }
      cursor = match.index + match[0].length;
    }
    if (cursor < line.length) {
      scanSegment(line.slice(cursor));
    }
  };

  let idx = 0;
  while (idx < lines.length) {
    const line = lines[idx] ?? "";
    const fenceMatch = /^(`{3,})([\w.+-]*)\s*$/.exec(line);
    if (fenceMatch && fenceMatch[1]) {
      const fence = fenceMatch[1];
      let closeIndex = -1;
      for (let j = idx + 1; j < lines.length; j += 1) {
        if ((lines[j] ?? "").trim() === fence) {
          closeIndex = j;
          break;
        }
      }
      if (closeIndex !== -1) {
        idx = closeIndex + 1;
        continue;
      }
    }
    scanLine(line);
    idx += 1;
  }

  return tokens;
}

/**
 * Extracts structured context records from serialized composer Markdown (outside fenced/inline code)
 * plus optional saved `sidecarTabs` so `@tab` records retain their `tabId` and `mentionId`.
 */
export function extractContextRecordsFromMarkdown(
  text: string,
  sidecarTabs?: ReadonlyArray<ComposerContextRecord>,
): ComposerContextRecord[] {
  if (text.length === 0) return [];
  const collector = new RecordCollector();
  const links = scanMarkdownLinksOutsideCode(text);

  for (const { rawLabel, href, fullMatch } of links) {
    if (href.startsWith("goat-context://")) continue;

    if (href.startsWith("thread:") && /^Thread:\s+/.test(rawLabel)) {
      const rest = href.slice("thread:".length);
      if (rest.length > 0) {
        const colonIdx = rest.indexOf(":");
        const rawHost = colonIdx > 0 ? safeDecodeURIComponent(rest.slice(0, colonIdx)).trim() : "";
        const rawId = colonIdx > 0 ? rest.slice(colonIdx + 1) : rest;
        if (rawId.length > 0) {
          const threadId = safeDecodeURIComponent(rawId);
          const title = unescapeReadableLinkLabel(rawLabel.replace(/^Thread:\s+/, ""));
          const host = rawHost && rawHost !== GOAT2_ENVIRONMENT_ID ? rawHost : undefined;
          const matchedThread = sidecarTabs?.find(
            (record): record is Extract<ComposerContextRecord, { readonly kind: "thread" }> =>
              record.kind === "thread" &&
              record.threadId === threadId &&
              (record.machine?.nodeId ?? undefined) === host,
          );
          collector.addThread({
            threadId,
            title,
            ...(matchedThread?.mentionId ? { mentionId: matchedThread.mentionId } : {}),
            ...(matchedThread?.machine ? { machine: matchedThread.machine } : host ? { host } : {}),
          });
        }
      }
      continue;
    }

    if (href.startsWith("app:") && rawLabel.startsWith("@")) {
      const rest = href.slice("app:".length);
      if (rest.length > 0) {
        const colonIdx = rest.indexOf(":");
        const bundleId = safeDecodeURIComponent(colonIdx >= 0 ? rest.slice(0, colonIdx) : rest);
        const windowId = colonIdx >= 0 ? safeDecodeURIComponent(rest.slice(colonIdx + 1)) : "";
        const decodedLabel = unescapeReadableLinkLabel(rawLabel.slice(1));
        if (windowId.length > 0) {
          const sepIdx = decodedLabel.indexOf(" · ");
          const appName = sepIdx >= 0 ? decodedLabel.slice(0, sepIdx) : decodedLabel;
          const windowTitle = sepIdx >= 0 ? decodedLabel.slice(sepIdx + 3) : "";
          collector.addWindow({
            appBundleId: bundleId,
            windowId,
            appName: appName || bundleId,
            windowTitle,
          });
        } else {
          collector.addApp({
            appBundleId: bundleId,
            name: decodedLabel || bundleId,
          });
        }
      }
      continue;
    }

    const matchedTab = matchTabRecordForMarkdownLink(rawLabel, href, fullMatch, sidecarTabs);
    if (matchedTab) {
      collector.addTab(matchedTab);
    }
  }

  return collector.finish();
}

/**
 * Merges primary and fallback context records without conflicting `mentionId`s or duplicate targets,
 * enforcing the `MAX_COMPOSER_CONTEXT_RECORDS` (32) cap and PR-chip exclusion.
 */
export function mergeContextRecords(
  primary: ReadonlyArray<ComposerContextRecord>,
  fallback: ReadonlyArray<ComposerContextRecord>,
): ComposerContextRecord[] {
  const collector = new RecordCollector();
  for (const record of primary) {
    collector.addRecord(record);
  }
  for (const record of fallback) {
    collector.addRecord(record);
  }
  return collector.finish();
}

/**
 * Drops saved `tab` sidecar records whose `[title](url)` link no longer appears in `text`
 * (outside code blocks/spans) so deleted `@tab` chips are never leaked on submit.
 * Non-`tab` records are preserved (sanitized and deduplicated).
 */
export function pruneStaleTabContextRecords(
  text: string,
  records: ReadonlyArray<ComposerContextRecord>,
): ComposerContextRecord[] {
  if (records.length === 0) return [];
  const hasTabs = records.some((record) => record.kind === "tab");
  const links = hasTabs ? scanMarkdownLinksOutsideCode(text) : [];
  const collector = new RecordCollector();

  for (const record of records) {
    if (record.kind !== "tab") {
      collector.addRecord(record);
      continue;
    }
    if (isPullRequestTabId(record.tabId)) continue;
    const stillPresent = links.some((link) =>
      doesMarkdownLinkMatchTabRecord(link.rawLabel, link.href, link.fullMatch, record),
    );
    if (stillPresent) {
      collector.addTab(record);
    }
  }

  return collector.finish();
}

/** Validates and normalizes an untrusted persisted record (e.g. from localStorage drafts). */
export function sanitizeContextRecord(raw: unknown): ComposerContextRecord | null {
  if (typeof raw !== "object" || raw === null) return null;
  const candidate = raw as Record<string, unknown>;
  const collector = new RecordCollector();
  switch (candidate.kind) {
    case "tab":
      collector.addTab({
        tabId: candidate.tabId,
        title: candidate.title,
        url: candidate.url,
        environmentId: candidate.environmentId,
        browserInstanceId: candidate.browserInstanceId,
        mentionId: candidate.mentionId,
      });
      break;
    case "app":
      collector.addApp({
        appBundleId: candidate.appBundleId,
        name: candidate.name,
        mentionId: candidate.mentionId,
      });
      break;
    case "window":
      collector.addWindow({
        appBundleId: candidate.appBundleId,
        windowId: candidate.windowId,
        appName: candidate.appName,
        windowTitle: candidate.windowTitle,
        mentionId: candidate.mentionId,
      });
      break;
    case "thread":
      collector.addThread({
        threadId: candidate.threadId,
        title: candidate.title,
        mentionId: candidate.mentionId,
        machine: candidate.machine,
      });
      break;
    default:
      return null;
  }
  return collector.finish()[0] ?? null;
}

/** Validates and deduplicates an untrusted list of persisted records. */
export function sanitizeContextRecords(raw: unknown): ComposerContextRecord[] {
  if (!Array.isArray(raw) || raw.length === 0) return [];
  const collector = new RecordCollector();
  for (const item of raw) {
    const sanitized = sanitizeContextRecord(item);
    if (sanitized) {
      collector.addRecord(sanitized);
    }
  }
  return collector.finish();
}

/** Shallow structural equality check for two `ComposerContextRecord` arrays. */
export function areContextRecordsEqual(
  a: ReadonlyArray<ComposerContextRecord> | undefined,
  b: ReadonlyArray<ComposerContextRecord> | undefined,
): boolean {
  const left = a ?? [];
  const right = b ?? [];
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const x = left[i];
    const y = right[i];
    if (!x || !y || x.kind !== y.kind || x.mentionId !== y.mentionId) return false;
    if (x.kind === "tab" && y.kind === "tab") {
      if (
        x.tabId !== y.tabId ||
        x.title !== y.title ||
        x.url !== y.url ||
        x.environmentId !== y.environmentId ||
        x.browserInstanceId !== y.browserInstanceId
      ) {
        return false;
      }
    } else if (x.kind === "app" && y.kind === "app") {
      if (x.appBundleId !== y.appBundleId || x.name !== y.name) return false;
    } else if (x.kind === "window" && y.kind === "window") {
      if (
        x.appBundleId !== y.appBundleId ||
        x.windowId !== y.windowId ||
        x.appName !== y.appName ||
        x.windowTitle !== y.windowTitle
      ) {
        return false;
      }
    } else if (x.kind === "thread" && y.kind === "thread") {
      if (
        x.threadId !== y.threadId ||
        x.title !== y.title ||
        x.machine?.nodeId !== y.machine?.nodeId ||
        x.machine?.name !== y.machine?.name
      ) {
        return false;
      }
    }
  }
  return true;
}

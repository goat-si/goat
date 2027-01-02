// Single-snapshot span collection, sorted PEM boundary binary-search segmentation,
// union span merge, and single-pass rendering for @goat2/secret-redaction.

export type TextRule =
  | {
      id: string;
      kind: "regex";
      pattern: string;
      flags: string;
      keep: number[];
      redactGroup?: number;
      separator: string;
      wrap?: string;
      notFollowedBy?: string;
      followedBy?: string;
    }
  | {
      id: string;
      kind: "named";
      pattern: string;
      flags: string;
      nameGroup: number;
      numericGroup?: number;
      keep: number[];
      wrap: string;
      decodeName?: "percent-ascii" | "json-ascii";
    }
  | {
      id: string;
      kind: "luhn";
      pattern: string;
      flags: string;
      keep: number[];
      digitsGroup: number;
      minDigits: number;
      maxDigits: number;
      issuerPrefix: string;
      notFollowedBy?: string;
    };

export type CompiledRule = {
  rule: TextRule;
  regex: RegExp;
  anchoredRegex: RegExp | null;
  issuer: RegExp | null;
  notFollowedBy: RegExp | null;
  followedBy: RegExp | null;
};

export type MarkerFormat = { prefix: string; suffix: string };

export type RedactSpan = {
  start: number;
  end: number;
  priority: number;
  ruleId?: string;
  format?: MarkerFormat;
};

export interface SecretTextSpan {
  readonly start: number;
  readonly end: number;
  readonly ruleId: string;
}

type SpanRange = { start: number; end: number };

const PEM_RULE_IDS = new Set(["pem-private-key-block", "pem-private-key-header"]);

const STRUCTURAL_RULE_IDS = new Set([
  "header-line",
  "json-secret-pair",
  "query-secret-param",
  "cli-secret-flag",
  "url-userinfo",
  "secret-assignment-json-escaped-double",
  "secret-assignment-json-escaped-unclosed",
  "secret-assignment-quoted-double",
  "secret-assignment-unclosed-double",
  "secret-assignment-quoted-single",
  "secret-assignment-unclosed-single",
  "secret-assignment",
  "credential-field-quoted",
  "credential-field-quoted-name-bare-value",
  "credential-field",
]);

const SKIP_PEM_BOUNDARY_START_IDS = new Set(["header-line", "json-secret-pair", "query-secret-param"]);

const SKIP_ENCODED_REDACTED_IDS = new Set(["query-secret-param", "secret-assignment"]);

const SKIP_EXACT_REDACTED_IDS = new Set([
  "url-userinfo",
  "secret-assignment-json-escaped-double",
  "secret-assignment-json-escaped-unclosed",
  "secret-assignment-quoted-double",
  "secret-assignment-unclosed-double",
  "secret-assignment-quoted-single",
  "secret-assignment-unclosed-single",
]);

function isPemRule(rule: TextRule): boolean {
  return PEM_RULE_IDS.has(rule.id);
}

function isStructuralRule(rule: TextRule): boolean {
  return STRUCTURAL_RULE_IDS.has(rule.id);
}

function needsPemBoundaryStartCheck(rule: TextRule): boolean {
  return isStructuralRule(rule) && !SKIP_PEM_BOUNDARY_START_IDS.has(rule.id);
}

export function canMatchExposedBoundary(rule: TextRule): boolean {
  return !isPemRule(rule) && rule.id !== "header-line";
}

function firstRangeEndingAfter(ranges: readonly SpanRange[], offset: number): number {
  let lo = 0;
  let hi = ranges.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const range = ranges[mid];
    if (range && range.end <= offset) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** Binary-search check: whether `[start, end)` is completely contained inside a sorted disjoint PEM block. */
function pemBlockContaining(pemBlocks: readonly SpanRange[], start: number, end: number): boolean {
  if (pemBlocks.length === 0) return false;
  const block = pemBlocks[firstRangeEndingAfter(pemBlocks, start)];
  return block !== undefined && block.start <= start && end <= block.end;
}

/** Partitions `[0, textLength)` into sorted non-empty segments outside `pemBlocks`. */
function nonPemSegments(textLength: number, pemBlocks: readonly SpanRange[]): SpanRange[] {
  if (pemBlocks.length === 0) {
    return textLength === 0 ? [] : [{ start: 0, end: textLength }];
  }
  const segments: SpanRange[] = [];
  let cursor = 0;
  for (const block of pemBlocks) {
    if (cursor < block.start) segments.push({ start: cursor, end: block.start });
    if (block.end > cursor) cursor = block.end;
  }
  if (cursor < textLength) segments.push({ start: cursor, end: textLength });
  return segments;
}

/**
 * Sorts candidate spans by `(start ASC, priority ASC, end DESC)` and union-merges overlapping spans
 * in a single linear pass. Adjacent non-overlapping spans (`next.start === last.end`) stay separate.
 */
function mergeSpans(spans: RedactSpan[]): RedactSpan[] {
  if (spans.length <= 1) return spans;
  spans.sort((a, b) => a.start - b.start || a.priority - b.priority || b.end - a.end);
  const merged: RedactSpan[] = [];
  for (const span of spans) {
    const last = merged[merged.length - 1];
    if (last) {
      if (last.start < last.end && span.start < last.end) {
        if (span.end > last.end) last.end = span.end;
        if (!last.format && span.format && span.start === last.start) last.format = span.format;
        continue;
      }
      if (last.start === last.end && span.start === last.start) {
        last.end = span.end;
        if (!last.format && span.format) last.format = span.format;
        continue;
      }
    }
    merged.push(span);
  }
  return merged;
}

export interface SnapshotHelpers {
  replacement: string;
  secretName: RegExp;
  exemptNumericTokenName: RegExp;
  decodeName(raw: string, how: "percent-ascii" | "json-ascii" | undefined): string;
  /** textLength: the length of the whole text the slice was cut from. */
  collectCardsInSlice(slice: string, baseOffset: number, compiled: CompiledRule, priority: number, textLength: number, out: RedactSpan[]): void;
  collectExposedCardAtStart(gap: string, baseOffset: number, compiled: CompiledRule, priority: number, out: RedactSpan[]): void;
}

function buildCredentialSpan(
  slice: string,
  baseOffset: number,
  compiled: CompiledRule,
  match: RegExpExecArray,
  priority: number,
  helpers: SnapshotHelpers,
): RedactSpan | null {
  const { rule, notFollowedBy, followedBy } = compiled;
  if (rule.kind === "luhn") return null;

  const wholeStart = match.index;
  const wholeEnd = wholeStart + match[0].length;
  if (notFollowedBy) {
    notFollowedBy.lastIndex = wholeEnd;
    if (notFollowedBy.test(slice)) return null;
  }
  if (followedBy) {
    followedBy.lastIndex = wholeEnd;
    if (!followedBy.test(slice)) return null;
  }
  if (rule.kind === "named") {
    const decoded = helpers.decodeName(match[rule.nameGroup] ?? "", rule.decodeName);
    if (!helpers.secretName.test(decoded)) return null;
    if (
      rule.numericGroup !== undefined &&
      match[rule.numericGroup] !== undefined &&
      helpers.exemptNumericTokenName.test(decoded)
    ) {
      return null;
    }
  }

  // The keep captures cover the contiguous prefix of the match.
  const start = rule.keep.reduce((offset, group) => offset + (match[group]?.length ?? 0), wholeStart);
  let end = wholeEnd;
  if (rule.kind === "regex" && rule.redactGroup !== undefined) {
    const groupValue = match[rule.redactGroup];
    if (groupValue === undefined) return null;
    end = start + groupValue.length;
  }
  const value = slice.slice(start, end);
  if (SKIP_ENCODED_REDACTED_IDS.has(rule.id)) {
    if (value === helpers.replacement || value.toUpperCase() === "%5BREDACTED%5D") return null;
  } else if (SKIP_EXACT_REDACTED_IDS.has(rule.id)) {
    if (value === helpers.replacement) return null;
  }

  const wrap = rule.wrap ?? "";
  const prefix = (rule.kind === "regex" ? rule.separator : "") + wrap;
  if (prefix.length > 0 || wrap.length > 0) {
    return {
      start: baseOffset + start,
      end: baseOffset + end,
      priority,
      ruleId: rule.id,
      format: { prefix, suffix: wrap },
    };
  }
  return { start: baseOffset + start, end: baseOffset + end, priority, ruleId: rule.id };
}

function collectCredentialSpansInSlice(
  slice: string,
  baseOffset: number,
  compiled: CompiledRule,
  priority: number,
  helpers: SnapshotHelpers,
  pemBlocks: readonly SpanRange[],
  out: RedactSpan[],
): void {
  const { rule, regex } = compiled;
  const hasRedactGroup = rule.kind === "regex" && rule.redactGroup !== undefined;
  regex.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = regex.exec(slice)) !== null) {
    const span = buildCredentialSpan(slice, baseOffset, compiled, match, priority, helpers);
    if (span) {
      if (hasRedactGroup) {
        const localEnd = span.end - baseOffset;
        if (localEnd > match.index && localEnd < regex.lastIndex) {
          // Resume before trailing delimiter (e.g. `@` in url-userinfo) so chained URLs
          // keep their left boundary on pass 1.
          regex.lastIndex = localEnd;
        }
      }
      if (pemBlocks.length === 0 || !pemBlockContaining(pemBlocks, span.start, span.end)) {
        out.push(span);
      }
    }
    if (match[0].length === 0) regex.lastIndex++;
  }
}

function collectBoundaryStartSpan(
  tail: string,
  baseOffset: number,
  compiled: CompiledRule,
  priority: number,
  helpers: SnapshotHelpers,
  out: RedactSpan[],
): void {
  const { anchoredRegex } = compiled;
  if (!anchoredRegex) return;
  anchoredRegex.lastIndex = 0;
  const match = anchoredRegex.exec(tail);
  if (!match) return;
  const span = buildCredentialSpan(tail, baseOffset, compiled, match, priority, helpers);
  if (span) out.push(span);
}

function renderSpans(
  snapshot: string,
  spans: readonly RedactSpan[],
  priorProtected: readonly SpanRange[],
  replacement: string,
): { text: string; newMarkers: SpanRange[]; allProtected: SpanRange[] } {
  const parts: string[] = [];
  const newMarkers: SpanRange[] = [];
  const allProtected: SpanRange[] = [];
  let emitted = 0;
  let outputLength = 0;
  let protIdx = 0;
  for (const span of spans) {
    while (protIdx < priorProtected.length) {
      const prot = priorProtected[protIdx];
      if (!prot || prot.end > span.start) break;
      allProtected.push({
        start: outputLength + (prot.start - emitted),
        end: outputLength + (prot.end - emitted),
      });
      protIdx++;
    }
    const before = snapshot.slice(emitted, span.start);
    parts.push(before);
    outputLength += before.length;
    const markerStart = outputLength;
    const marker = (span.format?.prefix ?? "") + replacement + (span.format?.suffix ?? "");
    parts.push(marker);
    outputLength += marker.length;
    const range = { start: markerStart, end: outputLength };
    newMarkers.push(range);
    allProtected.push(range);
    emitted = span.end;
  }
  while (protIdx < priorProtected.length) {
    const prot = priorProtected[protIdx];
    if (prot) {
      allProtected.push({
        start: outputLength + (prot.start - emitted),
        end: outputLength + (prot.end - emitted),
      });
    }
    protIdx++;
  }
  parts.push(snapshot.slice(emitted));
  return { text: parts.join(""), newMarkers, allProtected };
}

function nextProtectedStartAfter(protectedRanges: readonly SpanRange[], offset: number, textLength: number): number {
  let lo = 0;
  let hi = protectedRanges.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const range = protectedRanges[mid];
    if (range && range.start < offset) lo = mid + 1;
    else hi = mid;
  }
  const next = protectedRanges[lo];
  return next ? next.start : textLength;
}

/**
 * Single-snapshot redaction engine matching `crates/goat2-secret-redaction/src/spans.rs`:
 * 1. Collects and union-merges sorted PEM block boundaries from the immutable snapshot.
 * 2. Segments non-PEM regions via binary-search-friendly sorted boundaries.
 * 3. Collects all credential & card candidate spans against the immutable snapshot.
 * 4. Union-merges overlapping spans in O(M log M) and renders once.
 * 5. Checks post-render exposed card boundaries (excluding rendered marker intervals).
 */
export function redactSnapshot(
  snapshot: string,
  first: readonly CompiledRule[],
  base: readonly CompiledRule[],
  helpers: SnapshotHelpers,
): string {
  if (snapshot.length === 0) return snapshot;
  const allRules: Array<{ priority: number; compiled: CompiledRule }> = [];
  let priorityIndex = 0;
  for (const compiled of first) allRules.push({ priority: priorityIndex++, compiled });
  for (const compiled of base) allRules.push({ priority: priorityIndex++, compiled });

  // 1. Collect PEM spans first and merge them into sorted disjoint boundaries.
  const pemCandidates: RedactSpan[] = [];
  for (const { priority, compiled } of allRules) {
    if (isPemRule(compiled.rule)) {
      collectCredentialSpansInSlice(snapshot, 0, compiled, priority, helpers, [], pemCandidates);
    }
  }
  const mergedPems = mergeSpans(pemCandidates);
  const pemBlocks: SpanRange[] = [];
  for (const span of mergedPems) {
    if (span.start < span.end) pemBlocks.push({ start: span.start, end: span.end });
  }
  const segments = nonPemSegments(snapshot.length, pemBlocks);

  // 2. Collect all candidate spans against the immutable snapshot.
  const candidates: RedactSpan[] = [...mergedPems];
  for (const { priority, compiled } of allRules) {
    if (isPemRule(compiled.rule)) continue;
    if (compiled.rule.kind === "luhn") {
      for (const seg of segments) {
        const slice = seg.start === 0 && seg.end === snapshot.length ? snapshot : snapshot.slice(seg.start, seg.end);
        helpers.collectCardsInSlice(slice, seg.start, compiled, priority, snapshot.length, candidates);
      }
      continue;
    }
    if (isStructuralRule(compiled.rule)) {
      collectCredentialSpansInSlice(snapshot, 0, compiled, priority, helpers, pemBlocks, candidates);
      if (pemBlocks.length > 0 && needsPemBoundaryStartCheck(compiled.rule)) {
        for (const seg of segments) {
          if (seg.start > 0) {
            const slice = snapshot.slice(seg.start, seg.end);
            collectBoundaryStartSpan(slice, seg.start, compiled, priority, helpers, candidates);
          }
        }
      }
    } else {
      for (const seg of segments) {
        const slice = seg.start === 0 && seg.end === snapshot.length ? snapshot : snapshot.slice(seg.start, seg.end);
        collectCredentialSpansInSlice(slice, seg.start, compiled, priority, helpers, [], candidates);
      }
    }
  }

  // 3. Union-merge overlapping spans and render once.
  const merged = mergeSpans(candidates);
  if (merged.length === 0) return snapshot;
  let rendered = renderSpans(snapshot, merged, [], helpers.replacement);

  // 4. A credential replacement can expose an immediately adjacent boundary (e.g. an AWS key
  // glued to a card number or prefix-bounded token). Check only the bounded gap right after each
  // newly rendered marker using anchored O(1) rules; preserve all prior-round protected markers
  // so rendered replacements are never re-scanned across rounds.
  const MAX_EXPOSED_ROUNDS = 4;
  for (let round = 0; round < MAX_EXPOSED_ROUNDS; round++) {
    const exposed: RedactSpan[] = [];
    const { text, newMarkers, allProtected } = rendered;
    for (const marker of newMarkers) {
      const gapStart = marker.end;
      const gapEnd = nextProtectedStartAfter(allProtected, gapStart, text.length);
      if (gapStart >= gapEnd) continue;
      const code = text.charCodeAt(gapStart);
      const isCandidateStart =
        (code >= 48 && code <= 57) ||
        (code >= 65 && code <= 90) ||
        (code >= 97 && code <= 122) ||
        code === 45 ||
        code === 95;
      if (!isCandidateStart) continue;
      const gap = text.slice(gapStart, gapEnd);
      for (const { priority, compiled } of allRules) {
        if (!canMatchExposedBoundary(compiled.rule)) continue;
        if (compiled.rule.kind === "luhn") {
          helpers.collectExposedCardAtStart(gap, gapStart, compiled, priority, exposed);
        } else {
          collectBoundaryStartSpan(gap, gapStart, compiled, priority, helpers, exposed);
        }
      }
    }
    const mergedExposed = mergeSpans(exposed);
    if (mergedExposed.length === 0) break;
    rendered = renderSpans(text, mergedExposed, allProtected, helpers.replacement);
  }
  return rendered.text;
}

/**
 * Collects merged secret spans for a chosen ordered list of compiled rules without mutating or
 * rendering `snapshot`. For `bearer-auth` (whose `keep` ends right after `"Bearer"`), advances
 * `start` past leading ASCII spaces/tabs so callers get exact token coordinates with no leading
 * whitespace.
 */
export function collectRuleSpans(
  snapshot: string,
  orderedRules: readonly CompiledRule[],
  helpers: SnapshotHelpers,
): SecretTextSpan[] {
  if (snapshot.length === 0 || orderedRules.length === 0) return [];
  const allRules = orderedRules.map((compiled, priority) => ({ priority, compiled }));

  const pemCandidates: RedactSpan[] = [];
  for (const { priority, compiled } of allRules) {
    if (isPemRule(compiled.rule)) {
      collectCredentialSpansInSlice(snapshot, 0, compiled, priority, helpers, [], pemCandidates);
    }
  }
  const mergedPems = mergeSpans(pemCandidates);
  const pemBlocks: SpanRange[] = [];
  for (const span of mergedPems) {
    if (span.start < span.end) pemBlocks.push({ start: span.start, end: span.end });
  }
  const segments = nonPemSegments(snapshot.length, pemBlocks);

  const candidates: RedactSpan[] = [...mergedPems];
  for (const { priority, compiled } of allRules) {
    if (isPemRule(compiled.rule)) continue;
    if (compiled.rule.kind === "luhn") {
      for (const seg of segments) {
        const slice = seg.start === 0 && seg.end === snapshot.length ? snapshot : snapshot.slice(seg.start, seg.end);
        helpers.collectCardsInSlice(slice, seg.start, compiled, priority, snapshot.length, candidates);
      }
      continue;
    }
    const rawCount = candidates.length;
    if (isStructuralRule(compiled.rule)) {
      collectCredentialSpansInSlice(snapshot, 0, compiled, priority, helpers, pemBlocks, candidates);
      if (pemBlocks.length > 0 && needsPemBoundaryStartCheck(compiled.rule)) {
        for (const seg of segments) {
          if (seg.start > 0) {
            const slice = snapshot.slice(seg.start, seg.end);
            collectBoundaryStartSpan(slice, seg.start, compiled, priority, helpers, candidates);
          }
        }
      }
    } else {
      for (const seg of segments) {
        const slice = seg.start === 0 && seg.end === snapshot.length ? snapshot : snapshot.slice(seg.start, seg.end);
        collectCredentialSpansInSlice(slice, seg.start, compiled, priority, helpers, [], candidates);
      }
    }
    if (compiled.rule.id === "bearer-auth") {
      for (let i = rawCount; i < candidates.length; i++) {
        const span = candidates[i];
        if (!span) continue;
        while (span.start < span.end && (snapshot.charCodeAt(span.start) === 32 || snapshot.charCodeAt(span.start) === 9)) {
          span.start += 1;
        }
      }
    }
  }

  const merged = mergeSpans(candidates);
  const out: SecretTextSpan[] = [];
  for (const span of merged) {
    if (span.start < span.end) {
      out.push({ start: span.start, end: span.end, ruleId: span.ruleId ?? "unknown" });
    }
  }
  return out;
}

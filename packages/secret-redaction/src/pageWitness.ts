// What the in-page wait and the action witness take and answer (packages/browser-core/src/page-scripts/page_wait.js and
// page_witness.js). Both run in an isolated world and hand back booleans, counters and non-reversible hashes only:
// they never return page text, and never read the value of a password or other sensitive field.

export interface PageWaitClip {
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
}

export interface PageWaitFrameRule {
  readonly origin?: string;
  readonly src?: string;
  readonly id?: string;
  readonly name?: string;
}

/** A DOM wait checked inside the page (MutationObserver + animation frame, immediate first check). */
export interface PageWaitArgs {
  readonly selector?: string;
  readonly text?: string;
  readonly state?: string;
  readonly enabled?: boolean;
  readonly checked?: boolean;
  readonly selected?: boolean;
  readonly allowSameOriginFrames?: boolean;
  readonly admittedOrigins?: ReadonlyArray<string>;
  readonly admittedFrames?: ReadonlyArray<PageWaitFrameRule>;
  readonly offsetX?: number;
  readonly offsetY?: number;
  readonly scale?: number;
  readonly clip?: PageWaitClip;
  readonly timeoutMs: number;
}

export type PageWaitReason =
  | "invalid_selector"
  | "selector_not_found"
  | "not_visible"
  | "still_visible"
  | "still_attached"
  | "state_mismatch"
  | "text_not_found"
  | "text_offscreen";

export interface PageWaitResult {
  readonly met: boolean;
  readonly elapsedMs: number;
  readonly selectorMatched?: boolean;
  readonly reason?: PageWaitReason;
}

/** What one witness read returns: the document's id, mutation and event counters, and the focused field's hashes. */
export interface PageActionWitness {
  readonly docId: string;
  readonly mutSeq: number;
  readonly eventSeq: number;
  readonly quietMs: number;
  readonly activeElement?: PageActiveElement | null;
}

export interface PageActiveElement {
  readonly tagName?: string;
  readonly focusId?: number;
  readonly filled?: boolean;
  readonly checked?: boolean;
  readonly expanded?: boolean;
  readonly valueHash?: string;
  readonly textHash?: string;
  readonly selectionStart?: number;
  readonly selectionEnd?: number;
  /** The same field's filled flag and value hash when it last got focus (no hash for a sensitive field). */
  readonly focusFilled?: boolean;
  readonly focusValueHash?: string;
}

export interface PageWitnessArgs {
  /** Wait (up to settleMs) for a mutation or input event past these counters before reading. */
  readonly sinceMutSeq?: number;
  readonly sinceEventSeq?: number;
  readonly settleMs?: number;
  readonly readActiveElement?: boolean;
}

/** Mutation evidence needs this long without a structural mutation before the action (a busy page proves nothing). */
export const WITNESS_QUIET_MS = 200;
/** Upper bound for the in-page wait; the caller's deadline usually ends it first. */
export const MAX_PAGE_WAIT_MS = 120_000;

const WAIT_REASONS: ReadonlySet<string> = new Set([
  "invalid_selector",
  "selector_not_found",
  "not_visible",
  "still_visible",
  "still_attached",
  "state_mismatch",
  "text_not_found",
  "text_offscreen",
]);

export function parsePageWaitResult(raw: unknown): PageWaitResult | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  if (typeof obj["met"] !== "boolean" || typeof obj["elapsedMs"] !== "number" || !Number.isFinite(obj["elapsedMs"])) return null;
  const reason = obj["reason"];
  return {
    met: obj["met"],
    elapsedMs: Math.max(0, Math.round(obj["elapsedMs"])),
    ...(typeof obj["selectorMatched"] === "boolean" ? { selectorMatched: obj["selectorMatched"] } : {}),
    ...(typeof reason === "string" && WAIT_REASONS.has(reason) ? { reason: reason as PageWaitReason } : {}),
  };
}

const isCount = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

function parseActive(raw: unknown): PageActiveElement | null | undefined {
  if (raw === null) return null;
  if (raw === undefined || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const obj = raw as Record<string, unknown>;
  const hash = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{16}$/.test(value);
  return {
    ...(typeof obj["tagName"] === "string" && obj["tagName"].length <= 64 ? { tagName: obj["tagName"] } : {}),
    ...(isCount(obj["focusId"]) ? { focusId: obj["focusId"] } : {}),
    ...(typeof obj["filled"] === "boolean" ? { filled: obj["filled"] } : {}),
    ...(typeof obj["checked"] === "boolean" ? { checked: obj["checked"] } : {}),
    ...(typeof obj["expanded"] === "boolean" ? { expanded: obj["expanded"] } : {}),
    ...(hash(obj["valueHash"]) ? { valueHash: obj["valueHash"] } : {}),
    ...(hash(obj["textHash"]) ? { textHash: obj["textHash"] } : {}),
    ...(isCount(obj["selectionStart"]) ? { selectionStart: obj["selectionStart"] } : {}),
    ...(isCount(obj["selectionEnd"]) ? { selectionEnd: obj["selectionEnd"] } : {}),
    ...(typeof obj["focusFilled"] === "boolean" ? { focusFilled: obj["focusFilled"] } : {}),
    ...(hash(obj["focusValueHash"]) ? { focusValueHash: obj["focusValueHash"] } : {}),
  };
}

export function parsePageActionWitness(raw: unknown): PageActionWitness | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const docId = obj["docId"];
  if (typeof docId !== "string" || docId.length === 0 || docId.length > 64) return null;
  if (!isCount(obj["mutSeq"]) || !isCount(obj["eventSeq"]) || !isCount(obj["quietMs"])) return null;
  const activeElement = parseActive(obj["activeElement"]);
  return {
    docId,
    mutSeq: obj["mutSeq"],
    eventSeq: obj["eventSeq"],
    quietMs: obj["quietMs"],
    ...(activeElement !== undefined ? { activeElement } : {}),
  };
}

/**
 * Evidence two witness reads prove for an action: a replaced document, input/change/toggle events on the focused
 * element, or structural DOM mutations on a page that was quiet before the action. type_text never confirms on these
 * side effects because only its field's own value proves the text landed.
 */
export function witnessMutationEvidence(op: string, before: PageActionWitness | null | undefined, after: PageActionWitness | null | undefined): ReadonlyArray<string> {
  if (!before || !after) return [];
  if (before.docId !== after.docId) return op === "type_text" ? [] : ["observed:navigation"];
  if (op === "type_text") return [];
  const evidence: string[] = [];
  if (op !== "hover" && after.eventSeq > before.eventSeq) evidence.push("observed:input_event");
  if (after.mutSeq > before.mutSeq && before.quietMs >= WITNESS_QUIET_MS) evidence.push("observed:dom_mutated");
  return evidence;
}

/** Shortest known secret value the overlap check considers; shorter values match ordinary page text. */
const MIN_SECRET_CHARS = 4;

/**
 * Whether a text wait's needle overlaps a known secret value (it is any part of one, however short, or contains one)
 * or matches a redaction rule. Such a wait stays on the masked observe() path: answered in the page, a run of growing
 * guesses would read a secret the page shows one character at a time. null secrets (they could not be read) count as
 * an overlap, so a failed read never opens the page to guesses. Values shorter than observe()'s masking minimum are
 * left out: observe() shows them too.
 */
export function textOverlapsSecret(needle: string, secrets: ReadonlyArray<string> | null, redact: (text: string) => string): boolean {
  const wanted = needle.replace(/\s+/g, " ").trim();
  if (wanted.length === 0) return false;
  if (secrets === null || redact(wanted) !== wanted) return true;
  return secrets.some((raw) => {
    const value = raw.replace(/\s+/g, " ").trim();
    return value.length >= MIN_SECRET_CHARS && (wanted.includes(value) || value.includes(wanted));
  });
}

/** The selector with CSS escapes (\76 alue, \v) decoded, as the selector engine reads it. */
function decodeCssEscapes(selector: string): string {
  return selector
    .replace(/\\([0-9a-f]{1,6})\s?/gi, (_m, hex: string) => {
      const code = Number.parseInt(hex, 16);
      return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "\uFFFD";
    })
    .replace(/\\([^\n])/g, "$1");
}

/**
 * Wait selectors that could read an attribute's text back by repeated guesses are refused: partial attribute matches
 * ([data-token^="a"], *=, $=, ~=, |=) and any match on a value attribute. Exact matches such as [data-testid="panel"]
 * stay allowed: one guess at a whole value tells nothing about its parts.
 */
export function waitSelectorReadsAttributeText(selector: string): boolean {
  const decoded = decodeCssEscapes(selector);
  return /[~|^$*]\s*=/.test(decoded) || /\[\s*(?:(?:[\w-]*|\*)\|)?\s*value\s*[\]=~|^$*\s]/i.test(decoded);
}

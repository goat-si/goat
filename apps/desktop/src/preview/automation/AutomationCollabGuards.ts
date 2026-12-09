// Per-tab collaborative resume & unknown-effect safety guards (Wave C: BR-RESUME-01, BR-UNKNOWN-01).
// - After an incidental human click/typing auto-returns control to the agent, the next mutating call
//   must wait for a fresh observe() so stale refs and user dirty field values are never overwritten.
// - After a mutating call settles with an unknown outcome (lost_channel / deadline race), a per-tab
//   unknown-effect latch blocks new mutating requestIds until a read-back (observe / actionProbe)
//   confirms the post-action page state.
// - Compare-and-write: the guards remember the value the agent knows a text field holds (what it
//   last wrote there, or empty when an observation showed the field empty). When a person uses the
//   tab, those values are frozen; the agent's next write to such a field first checks the field
//   still holds the frozen value (matchElementValue) and is refused, nothing sent, when the person
//   changed it. The refusal is one-shot: after reading the field the agent may overwrite it.
import { refusal, type AutomationRefusal } from "./AutomationPort.ts";

export interface UnknownEffectRecord {
  readonly requestId: string;
  readonly method: string;
  readonly at: number;
}

/** The slice of an observed element the compare-and-write guard reads (never a field's value). */
export interface FieldBaselineElement {
  readonly backendNodeId: number;
  readonly field?: { readonly kind: string; readonly filled: boolean };
}

/** Field kinds whose value matchElementValue can compare and a person can type into. */
const BASELINE_FIELD_KINDS: ReadonlySet<string> = new Set(["text", "email", "number", "tel", "url", "search", "textarea"]);

export type FieldValueMatch = (expectedValue: string) => Promise<{ readonly matches: boolean } | AutomationRefusal>;

export interface AutomationCollabGuards {
  markNeedsFreshObserve(runtimeTabId: string): void;
  markObserved(runtimeTabId: string, elements?: ReadonlyArray<FieldBaselineElement>): void;
  /** A person started using the tab: freeze the field values the agent knows. */
  noteHumanEpisode(runtimeTabId: string): void;
  /** The agent's write to a field landed: `value` is what it holds now, `null` when unknown (typed text appends). */
  noteAgentFieldWrite(runtimeTabId: string, backendNodeId: number, value: string | null): void;
  /**
   * Refusal when a person changed the field since the agent last knew its value; null to go ahead.
   * `backendNodeId` null is a write without an element ref (typing at the focus, a point or a selector):
   * after a person's episode the first such write is refused, since nothing can be compared. A refused
   * request id stays refused when it is sent again; a new request id goes through.
   */
  verifyHumanEdit(runtimeTabId: string, backendNodeId: number | null, requestId: string, match: FieldValueMatch): Promise<AutomationRefusal | null>;
  latchUnknownEffect(runtimeTabId: string, requestId: string, method: string, at: number): void;
  clearUnknownEffect(runtimeTabId: string): void;
  hasUnknownEffect(runtimeTabId: string): boolean;
  needsFreshObserve(runtimeTabId: string): boolean;
  checkMutationAllowed(
    runtimeTabId: string,
    options?: { readonly allowDialogAnswer?: boolean },
  ): AutomationRefusal | null;
  clearTab(runtimeTabId: string): void;
  clearAll(): void;
}

export function createAutomationCollabGuards(): AutomationCollabGuards {
  const freshObserveRequired = new Set<string>();
  const unknownEffects = new Map<string, UnknownEffectRecord>();
  /** Per tab: field -> the value the agent knows it holds. */
  const known = new Map<string, Map<number, string>>();
  /** Per tab: field -> value frozen when a person started using the tab, still to be verified. */
  const frozen = new Map<string, Map<number, string>>();
  /** Tabs where a person's episode left an unverifiable write pending (no element ref to compare). */
  const unverified = new Set<string>();
  /** Per tab: request ids already refused, so a resend of the same id is refused again. */
  const refusedIds = new Map<string, Set<string>>();
  const MAX_REFUSED_IDS = 64;
  const editedRefusal = () =>
    refusal(
      "user_edited_field",
      "The person may have changed this field since you last saw it; nothing was sent. Read it, target it by ref, then write again if it should still change: the next write goes through.",
    );
  const rememberRefused = (tabId: string, requestId: string) => {
    let ids = refusedIds.get(tabId);
    if (!ids) refusedIds.set(tabId, (ids = new Set()));
    ids.add(requestId);
    if (ids.size > MAX_REFUSED_IDS) ids.delete(ids.values().next().value as string);
    return editedRefusal();
  };
  const tabMap = (maps: Map<string, Map<number, string>>, tabId: string) => {
    let map = maps.get(tabId);
    if (!map) maps.set(tabId, (map = new Map()));
    return map;
  };

  return {
    markNeedsFreshObserve(runtimeTabId) {
      freshObserveRequired.add(runtimeTabId);
    },
    markObserved(runtimeTabId, elements) {
      freshObserveRequired.delete(runtimeTabId);
      unknownEffects.delete(runtimeTabId);
      if (!elements) return;
      const values = tabMap(known, runtimeTabId);
      for (const element of elements) {
        if (!element.field || !BASELINE_FIELD_KINDS.has(element.field.kind)) continue;
        if (!element.field.filled) values.set(element.backendNodeId, "");
        else if (values.get(element.backendNodeId) === "") values.delete(element.backendNodeId);
      }
    },
    noteHumanEpisode(runtimeTabId) {
      unverified.add(runtimeTabId);
      const values = known.get(runtimeTabId);
      if (!values?.size) return;
      const pending = tabMap(frozen, runtimeTabId);
      // An older frozen value stays: it is what the agent knew before the person first acted.
      for (const [node, value] of values) if (!pending.has(node)) pending.set(node, value);
    },
    noteAgentFieldWrite(runtimeTabId, backendNodeId, value) {
      unverified.delete(runtimeTabId);
      frozen.get(runtimeTabId)?.delete(backendNodeId);
      if (value === null) known.get(runtimeTabId)?.delete(backendNodeId);
      else tabMap(known, runtimeTabId).set(backendNodeId, value);
    },
    async verifyHumanEdit(runtimeTabId, backendNodeId, requestId, match) {
      if (refusedIds.get(runtimeTabId)?.has(requestId)) return editedRefusal();
      if (backendNodeId === null) {
        if (!unverified.delete(runtimeTabId)) return null;
        return rememberRefused(runtimeTabId, requestId);
      }
      const pending = frozen.get(runtimeTabId);
      const expected = pending?.get(backendNodeId);
      if (pending === undefined || expected === undefined) return null;
      const result = await match(expected);
      if ("kind" in result) {
        // A sensitive field cannot be compared; a person's edit there is left to the page's own checks.
        if (result.reason === "redaction_refused") {
          pending.delete(backendNodeId);
          return null;
        }
        return result;
      }
      pending.delete(backendNodeId);
      if (result.matches) return null;
      known.get(runtimeTabId)?.delete(backendNodeId);
      return rememberRefused(runtimeTabId, requestId);
    },
    latchUnknownEffect(runtimeTabId, requestId, method, at) {
      unknownEffects.set(runtimeTabId, { requestId, method, at });
    },
    clearUnknownEffect(runtimeTabId) {
      unknownEffects.delete(runtimeTabId);
    },
    hasUnknownEffect(runtimeTabId) {
      return unknownEffects.has(runtimeTabId);
    },
    needsFreshObserve(runtimeTabId) {
      return freshObserveRequired.has(runtimeTabId);
    },
    checkMutationAllowed(runtimeTabId, options) {
      const latched = unknownEffects.get(runtimeTabId);
      if (latched !== undefined) {
        return refusal(
          "unavailable",
          `Previous mutating action (${latched.method}, request ${latched.requestId}) had an unknown outcome; call observe() or actionProbe() to verify page state before sending another mutation.`,
        );
      }
      if (!options?.allowDialogAnswer && freshObserveRequired.has(runtimeTabId)) {
        return refusal(
          "stale_generation",
          "The person interacted with this tab; call observe() before mutating again so stale refs and user edits are preserved.",
        );
      }
      return null;
    },
    clearTab(runtimeTabId) {
      freshObserveRequired.delete(runtimeTabId);
      unknownEffects.delete(runtimeTabId);
      known.delete(runtimeTabId);
      frozen.delete(runtimeTabId);
      unverified.delete(runtimeTabId);
      refusedIds.delete(runtimeTabId);
    },
    clearAll() {
      freshObserveRequired.clear();
      unknownEffects.clear();
      known.clear();
      frozen.clear();
      unverified.clear();
      refusedIds.clear();
    },
  };
}

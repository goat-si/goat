// After human input, require a fresh observation before writing. An unknown action outcome
// requires a read-back via observe() or actionProbe() before another mutation.
import { refusal, type AutomationRefusal } from "./AutomationPort.ts";

export interface UnknownEffectRecord {
  readonly requestId: string;
  readonly method: string;
  readonly at: number;
}

export interface FieldBaselineElement {
  readonly backendNodeId: number;
  readonly field?: { readonly kind: string; readonly filled: boolean };
}

const BASELINE_FIELD_KINDS: ReadonlySet<string> = new Set(["text", "email", "number", "tel", "url", "search", "textarea"]);
const RAW_COORD_CDP_METHODS: ReadonlySet<string> = new Set(["Input.dispatchMouseEvent", "Input.dispatchTouchEvent", "Input.dispatchDragEvent"]);

export type FieldValueMatch = (expectedValue: string) => Promise<{ readonly matches: boolean } | AutomationRefusal>;

export interface AutomationCollabGuards {
  markNeedsFreshObserve(runtimeTabId: string): void;
  /** Scroll-only human episode: invalidates raw `(x, y)` coordinates while preserving valid DOM refs. */
  markScrollOnlyReturn?(runtimeTabId: string): void;
  areRawCoordsInvalidated?(runtimeTabId: string): boolean;
  /** An `unseen` or `internal` look was for GOAT itself. */
  markObserved(runtimeTabId: string, elements?: ReadonlyArray<FieldBaselineElement>, look?: boolean | { readonly unseen?: boolean; readonly internal?: boolean }): void;
  noteHumanEpisode(runtimeTabId: string): void;
  /** The agent's write to a field landed: `value` is what it holds now, `null` when unknown (typed text appends). */
  noteAgentFieldWrite(runtimeTabId: string, backendNodeId: number, value: string | null): void;
  // After human input, refuse the first write if the field changed or there's no ref to compare.
  // Replays of a refused request stay refused.
  verifyHumanEdit(runtimeTabId: string, backendNodeId: number | null, requestId: string, match: FieldValueMatch): Promise<AutomationRefusal | null>;
  latchUnknownEffect(runtimeTabId: string, requestId: string, method: string, at: number): void;
  clearUnknownEffect(runtimeTabId: string): void;
  hasUnknownEffect(runtimeTabId: string): boolean;
  needsFreshObserve(runtimeTabId: string): boolean;
  checkMutationAllowed(
    runtimeTabId: string,
    options?: { readonly allowDialogAnswer?: boolean; readonly isRawCoordMethod?: boolean; readonly cdpMethod?: string },
  ): AutomationRefusal | null;
  clearTab(runtimeTabId: string): void;
  clearAll(): void;
}

export function createAutomationCollabGuards(): AutomationCollabGuards {
  const freshObserveRequired = new Set<string>();
  const rawCoordsInvalidated = new Set<string>();
  const unknownEffects = new Map<string, UnknownEffectRecord>();
  const known = new Map<string, Map<number, string>>();
  /** Per tab: field -> value frozen when a person started using the tab, still to be verified. */
  const frozen = new Map<string, Map<number, string>>();
  const unverified = new Set<string>();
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
      rawCoordsInvalidated.add(runtimeTabId);
    },
    markScrollOnlyReturn(runtimeTabId) {
      rawCoordsInvalidated.add(runtimeTabId);
    },
    areRawCoordsInvalidated(runtimeTabId) {
      return rawCoordsInvalidated.has(runtimeTabId);
    },
    markObserved(runtimeTabId, elements, look) {
      if (look === true || (typeof look === "object" && (look?.unseen === true || look?.internal === true))) return;
      freshObserveRequired.delete(runtimeTabId);
      rawCoordsInvalidated.delete(runtimeTabId);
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
      if ((options?.isRawCoordMethod === true || (options?.cdpMethod !== undefined && RAW_COORD_CDP_METHODS.has(options.cdpMethod))) && rawCoordsInvalidated.has(runtimeTabId)) {
        return refusal(
          "stale_generation",
          "The person scrolled this tab since your last observation; raw coordinates are no longer valid. Call observe() before clicking by coordinates.",
        );
      }
      return null;
    },
    clearTab(runtimeTabId) {
      freshObserveRequired.delete(runtimeTabId);
      rawCoordsInvalidated.delete(runtimeTabId);
      unknownEffects.delete(runtimeTabId);
      known.delete(runtimeTabId);
      frozen.delete(runtimeTabId);
      unverified.delete(runtimeTabId);
      refusedIds.delete(runtimeTabId);
    },
    clearAll() {
      freshObserveRequired.clear();
      rawCoordsInvalidated.clear();
      unknownEffects.clear();
      known.clear();
      frozen.clear();
      unverified.clear();
      refusedIds.clear();
    },
  };
}

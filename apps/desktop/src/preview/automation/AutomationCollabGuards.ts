// Per-tab collaborative resume & unknown-effect safety guards (Wave C: BR-RESUME-01, BR-UNKNOWN-01).
// - After an incidental human click/typing auto-returns control to the agent, the next mutating call
//   must wait for a fresh observe() so stale refs and user dirty field values are never overwritten.
// - After a mutating call settles with an unknown outcome (lost_channel / deadline race), a per-tab
//   unknown-effect latch blocks new mutating requestIds until a read-back (observe / actionProbe)
//   confirms the post-action page state.
import { refusal, type AutomationRefusal } from "./AutomationPort.ts";

export interface UnknownEffectRecord {
  readonly requestId: string;
  readonly method: string;
  readonly at: number;
}

export interface AutomationCollabGuards {
  markNeedsFreshObserve(runtimeTabId: string): void;
  markObserved(runtimeTabId: string): void;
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

  return {
    markNeedsFreshObserve(runtimeTabId) {
      freshObserveRequired.add(runtimeTabId);
    },
    markObserved(runtimeTabId) {
      freshObserveRequired.delete(runtimeTabId);
      unknownEffects.delete(runtimeTabId);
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
    },
    clearAll() {
      freshObserveRequired.clear();
      unknownEffects.clear();
    },
  };
}

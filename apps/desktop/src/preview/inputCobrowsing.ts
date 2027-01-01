import type { AgentKeyboardShield } from "./AgentKeyboardShield.ts";
import { isCopyChord, isModifierOnlyKey } from "./automation/AutomationHandBack.ts";
import type { TabStore } from "./TabLife.ts";

export interface CobrowsingDecayTimers {
  readonly actionMs: number;
  readonly typingMs: number;
  readonly scrollCopyMs: number;
  readonly holdMs: number;
}

export interface TabControlHook {
  readonly publish: (controller: "human" | "none", force?: boolean) => void;
  readonly cancelTimer: () => void;
  readonly isTimerActive: () => boolean;
}

export type HumanPayloadDecision =
  | { readonly action: "ignore" }
  | { readonly action: "release_hold"; readonly deadlineMs: number; readonly delayMs: number }
  | { readonly action: "explicit_human" }
  | { readonly action: "incidental_human"; readonly deadlineMs: number; readonly delayMs: number };

export type IdleTickDecision =
  | { readonly action: "stop" }
  | { readonly action: "wait"; readonly delayMs: number; readonly deadlineMs?: number }
  | { readonly action: "release" };

export function mouseDownHumanPayload(mouse: Electron.MouseInputEvent): Record<string, unknown> {
  const held =
    Array.isArray(mouse.modifiers) &&
    mouse.modifiers.some((m) => m === "leftbuttondown" || m === "rightbuttondown" || m === "middlebuttondown");
  return held ? { kind: "pointer", held: true } : { kind: "pointer" };
}

export function keyDownHumanPayload(input: Electron.Input, isIme: boolean): Record<string, unknown> | null {
  if (isIme) return { kind: "composition" };
  if (isModifierOnlyKey(input.key)) return null;
  return {
    kind: "key",
    key: input.key,
    ctrlKey: input.control,
    metaKey: input.meta,
    altKey: input.alt,
    shiftKey: input.shift,
  };
}

export function createInputCobrowsingTracker(
  timers: CobrowsingDecayTimers,
  hasOpenUserDialog?: (tabId: string) => boolean,
) {
  const incidentalTabs = new Set<string>();
  const mutatedTabs = new Set<string>();
  const scrolledTabs = new Set<string>();
  const heldPointerTabs = new Set<string>();
  const explicitTabs = new Set<string>();

  const clearEpisode = (tabId: string): void => {
    incidentalTabs.delete(tabId);
    mutatedTabs.delete(tabId);
    scrolledTabs.delete(tabId);
    heldPointerTabs.delete(tabId);
  };

  const evaluatePayload = (
    tabId: string,
    raw: unknown,
    nowMs: number,
    currentDeadlineMs: number,
    onPointerPress?: () => void,
  ): HumanPayloadDecision => {
    const obj = typeof raw === "object" && raw !== null ? (raw as Record<string, unknown>) : undefined;
    let payloadKind = obj?.["kind"];
    if (payloadKind === "hover") return { action: "ignore" };
    if (payloadKind === "pointerup") {
      if (!heldPointerTabs.delete(tabId)) return { action: "ignore" };
      if (!incidentalTabs.has(tabId) || explicitTabs.has(tabId) || hasOpenUserDialog?.(tabId) === true) {
        return { action: "ignore" };
      }
      return {
        action: "release_hold",
        deadlineMs: nowMs + timers.actionMs,
        delayMs: timers.actionMs,
      };
    }
    if (payloadKind === "key") {
      const key = typeof obj?.["key"] === "string" ? obj["key"] : "";
      if (key !== "" && isModifierOnlyKey(key)) return { action: "ignore" };
      if (
        key !== "" &&
        isCopyChord(key, {
          ctrlKey: obj?.["ctrlKey"] === true,
          metaKey: obj?.["metaKey"] === true,
          altKey: obj?.["altKey"] === true,
          shiftKey: obj?.["shiftKey"] === true,
        })
      ) {
        payloadKind = "copy";
      }
    }
    if (payloadKind === "pointer") {
      onPointerPress?.();
      if (obj?.["held"] === true) heldPointerTabs.add(tabId);
    }
    if (explicitTabs.has(tabId)) {
      clearEpisode(tabId);
      return { action: "explicit_human" };
    }
    const isTyping = payloadKind === "key" || payloadKind === "composition";
    const isScroll = payloadKind === "wheel";
    const isCopy = payloadKind === "copy";
    if (isScroll) scrolledTabs.add(tabId);
    if (!isScroll && !isCopy) mutatedTabs.add(tabId);
    const wasIncidental = incidentalTabs.has(tabId);
    incidentalTabs.add(tabId);
    const idleMs =
      hasOpenUserDialog?.(tabId) === true || heldPointerTabs.has(tabId)
        ? timers.holdMs
        : isTyping
          ? timers.typingMs
          : isScroll || isCopy
            ? timers.scrollCopyMs
            : timers.actionMs;
    const nextDeadline = nowMs + idleMs;
    const deadlineMs = wasIncidental ? Math.max(currentDeadlineMs, nextDeadline) : nextDeadline;
    return { action: "incidental_human", deadlineMs, delayMs: Math.max(1, deadlineMs - nowMs) };
  };

  const evaluateIdleTick = (tabId: string, nowMs: number, currentDeadlineMs: number): IdleTickDecision => {
    if (explicitTabs.has(tabId)) return { action: "stop" };
    if (hasOpenUserDialog?.(tabId) === true) {
      const deadlineMs = Math.max(currentDeadlineMs, nowMs + timers.holdMs);
      return { action: "wait", delayMs: timers.holdMs, deadlineMs };
    }
    const remaining = currentDeadlineMs - nowMs;
    if (remaining > 0) return { action: "wait", delayMs: remaining };
    heldPointerTabs.delete(tabId);
    return { action: "release" };
  };

  return {
    clearEpisode,
    clearTab: (tabId: string): void => {
      clearEpisode(tabId);
      explicitTabs.delete(tabId);
    },
    isIncidental: (tabId: string): boolean => incidentalTabs.has(tabId) && !explicitTabs.has(tabId),
    isScrollOnly: (tabId: string): boolean => scrolledTabs.has(tabId) && !mutatedTabs.has(tabId),
    isExplicit: (tabId: string): boolean => explicitTabs.has(tabId),
    setExplicit: (tabId: string, active: boolean): void => {
      if (active) {
        explicitTabs.add(tabId);
        clearEpisode(tabId);
      } else {
        explicitTabs.delete(tabId);
      }
    },
    evaluatePayload,
    evaluateIdleTick,
  };
}

export function yieldTabControlState(
  tabId: string,
  tracker: ReturnType<typeof createInputCobrowsingTracker>,
  store: TabStore,
  hook: TabControlHook | undefined,
  keyboardShield?: AgentKeyboardShield,
): void {
  tracker.clearTab(tabId);
  hook?.cancelTimer();
  if (hook) {
    hook.publish("none", true);
  } else {
    const current = store.get().get(tabId);
    if (current && current.controller === "human") {
      const state = { ...current, controller: "none" as const, updatedAt: store.nowIso() };
      store.set(tabId, state);
      store.emitIfCurrent(tabId, state);
    }
  }
  keyboardShield?.handedBack(tabId);
}

export function yieldThreadPreviewControl(
  store: TabStore,
  automation: { readonly agentThreadKey: (tabId: string) => string | null | undefined; readonly yieldThread: (threadKey: string) => void },
  input: { readonly yieldTab: (tabId: string) => void },
  threadKey: string,
): void {
  for (const tabId of store.get().keys()) {
    if (automation.agentThreadKey(tabId) === threadKey) input.yieldTab(tabId);
  }
  automation.yieldThread(threadKey);
}

// Unified 6-hook perceived-performance prewarm layer (PRD Part 5):
//   1. folded-turn      — folded turn summary expand prefetch
//   2. rail-destination — workspace rail destination chunk prewarm
//   3. sidebar-thread   — thread/bot row speculative route & transcript prewarm
//   4. right-panel-tab  — inactive right-panel tab (browser/device) chunk prewarm
//   5. settings-section — settings nav section chunk prewarm
//   6. composer-palette — command palette / new-bot dialog chunk prewarm
//
// Strictly L2-kit: zero L3/L4 imports, zero background polling timers, network-aware via
// createHoverIntent(), and lazy-loads its registry chunk on first prewarm trigger.
import {
  createHoverIntent,
  HOVER_PREFETCH_DELAY_MS,
  type ConnectionHints,
} from "./hoverPrefetch.ts";

/** Hover/focus dwell before each speculative hook fires. */
export const PERCEIVED_PERF_HOOK_DELAY_MS = {
  "folded-turn": HOVER_PREFETCH_DELAY_MS,
  "rail-destination": 90,
  "sidebar-thread": HOVER_PREFETCH_DELAY_MS,
  "right-panel-tab": 80,
  "settings-section": 90,
  "composer-palette": 60,
} as const;

export type PerceivedPerfHookId = keyof typeof PERCEIVED_PERF_HOOK_DELAY_MS;

export const PERCEIVED_PERF_HOOK_IDS = Object.keys(PERCEIVED_PERF_HOOK_DELAY_MS) as readonly PerceivedPerfHookId[];

/** Run a deduplicated, network-aware speculative prewarm task on the shared lazy registry. */
export function runPerceivedPerfPrewarm(
  hook: PerceivedPerfHookId,
  key: string,
  task: () => void | Promise<unknown>,
): Promise<void> {
  return import("./perceivedPerfPrewarmRegistry.ts").then((m) => m.runRegistryPrewarm(hook, key, task));
}

/** Keyboard focus only: a click focuses its control too, and that click loads by itself. */
export function isPrewarmFocusVisible(element: Element): boolean {
  try {
    return element.matches(":focus-visible");
  } catch {
    return true;
  }
}

export interface PrewarmRequiredHandlers {
  readonly onPointerEnter: (event: { readonly pointerType?: string; readonly currentTarget: Element }) => void;
  readonly onPointerLeave: (event: { readonly currentTarget: Element }) => void;
  readonly onPointerDown: (event?: unknown) => void;
  readonly onFocus: (event: { readonly currentTarget: Element }) => void;
  readonly onBlur: (event?: unknown) => void;
}

export interface PrewarmElementHandlers {
  readonly onPointerEnter?: ((event: { readonly pointerType?: string; readonly currentTarget: Element }) => void) | undefined;
  readonly onPointerLeave?: ((event: { readonly currentTarget: Element }) => void) | undefined;
  readonly onPointerDown?: ((event?: unknown) => void) | undefined;
  readonly onFocus?: ((event: { readonly currentTarget: Element }) => void) | undefined;
  readonly onBlur?: ((event?: unknown) => void) | undefined;
}

export interface PrewarmIntentController {
  readonly attachContainer: (node: Element | null) => () => void;
  readonly cancel: () => void;
  readonly propsFor: (key: string, enabled?: boolean) => PrewarmRequiredHandlers;
}

/**
 * Shared hover/focus intent controller for controls and lists (rail destinations, settings sections, bot rows, tabs).
 * Keeps at most one active timer across the whole list so sweeping across items never fans out work.
 */
export function createPrewarmIntentController(
  hook: PerceivedPerfHookId,
  onTrigger: (key: string) => void,
  options?: { readonly delayMs?: number | undefined; readonly connection?: (() => ConnectionHints | null | undefined) | undefined },
): PrewarmIntentController {
  let pendingKey: string | null = null;
  const intent = createHoverIntent(
    () => {
      const k = pendingKey;
      pendingKey = null;
      if (k !== null) onTrigger(k);
    },
    {
      delayMs: options?.delayMs ?? PERCEIVED_PERF_HOOK_DELAY_MS[hook],
      ...(options?.connection ? { connection: options.connection } : {}),
    },
  );
  const cancel = (): void => {
    pendingKey = null;
    intent.cancel();
  };
  const arm = (key: string): void => {
    if (pendingKey === key) return;
    cancel();
    pendingKey = key;
    intent.start();
  };
  return {
    attachContainer: () => cancel,
    cancel,
    propsFor: (key, enabled = true) => ({
      onPointerEnter: (e) => {
        if (enabled && e.pointerType !== "touch") arm(key);
      },
      onPointerLeave: (e) => {
        if (pendingKey === key && !isPrewarmFocusVisible(e.currentTarget)) cancel();
      },
      onPointerDown: cancel,
      onFocus: (e) => {
        if (enabled && isPrewarmFocusVisible(e.currentTarget)) arm(key);
      },
      onBlur: () => {
        if (pendingKey === key) cancel();
      },
    }),
  };
}

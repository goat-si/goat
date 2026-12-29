// Keep this layer independent of L3 and L4.
// Load the registry only on demand and respect connection limits without polling.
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

/** One timer per list prevents a pointer sweep from starting a load for every item. */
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

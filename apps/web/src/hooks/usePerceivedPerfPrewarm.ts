// React hooks for the unified 6-hook perceived-performance prewarm layer (L2-kit only).
// Zero useEffect / useMemo / useCallback so React Compiler & effect ratchets stay untouched.
import { useState, type FocusEvent, type PointerEvent } from "react";
import { createHoverIntent } from "~/lib/hoverPrefetch";
import {
  PERCEIVED_PERF_HOOK_DELAY_MS,
  createPrewarmIntentController,
  isPrewarmFocusVisible,
  runPerceivedPerfPrewarm,
  type PerceivedPerfHookId,
} from "~/lib/perceivedPerfPrewarm";
import { useStableCallback } from "./useStableCallback";

export interface UsePerceivedPerfPrewarmOptions {
  readonly hook: PerceivedPerfHookId;
  readonly key: string;
  readonly prewarm: () => void | Promise<unknown>;
  readonly enabled?: boolean | undefined;
  readonly delayMs?: number | undefined;
}

export interface PerceivedPerfPrewarmControlProps {
  readonly ref: (node: Element | null) => () => void;
  readonly onPointerEnter: (event: PointerEvent<Element>) => void;
  readonly onPointerLeave: (event: PointerEvent<Element>) => void;
  readonly onPointerDown: () => void;
  readonly onFocus: (event: FocusEvent<Element>) => void;
  readonly onBlur: () => void;
}

/** Single-control hover/focus prewarm hook for any of the 6 perceived-performance hooks. */
export function usePerceivedPerfPrewarm({
  hook,
  key,
  prewarm,
  enabled = true,
  delayMs,
}: UsePerceivedPerfPrewarmOptions): PerceivedPerfPrewarmControlProps {
  const trigger = useStableCallback(() => {
    void runPerceivedPerfPrewarm(hook, key, prewarm).catch(() => undefined);
  });
  const effectiveDelay = delayMs ?? PERCEIVED_PERF_HOOK_DELAY_MS[hook];
  const [intent] = useState(() => createHoverIntent(trigger, { delayMs: effectiveDelay }));
  return {
    ref: intent.ref,
    onPointerEnter: (event: PointerEvent<Element>) => {
      if (enabled && event.pointerType !== "touch") intent.start();
    },
    onPointerLeave: (event: PointerEvent<Element>) => {
      if (!isPrewarmFocusVisible(event.currentTarget)) intent.cancel();
    },
    onPointerDown: intent.cancel,
    onFocus: (event: FocusEvent<Element>) => {
      if (enabled && isPrewarmFocusVisible(event.currentTarget)) intent.start();
    },
    onBlur: intent.cancel,
  };
}

/** Multi-control hover/focus prewarm controller for lists (rail, settings nav, bot rows). */
export function usePerceivedPerfPrewarmList<K extends string = string>(
  hook: PerceivedPerfHookId,
  onPrewarm: ((key: K) => void) | undefined,
  options?: { readonly delayMs?: number | undefined },
) {
  const stablePrewarm = useStableCallback((key: string) => {
    onPrewarm?.(key as K);
  });
  const [controller] = useState(() =>
    createPrewarmIntentController(hook, stablePrewarm, { delayMs: options?.delayMs }),
  );
  return {
    containerRef: controller.containerRef,
    cancel: controller.cancel,
    propsFor: (key: K, enabled = true) => controller.propsFor(key, enabled && onPrewarm !== undefined),
  };
}

/** Hook 1 (folded-turn): hover/focus prewarm for a folded turn expand control. */
export function useFoldedTurnPrewarm(
  runId: string,
  onExpandFoldedTurn: ((runId: string) => void) | undefined,
  enabled: boolean,
): PerceivedPerfPrewarmControlProps {
  return usePerceivedPerfPrewarm({
    hook: "folded-turn",
    key: runId,
    prewarm: () => {
      onExpandFoldedTurn?.(runId);
    },
    enabled: enabled && onExpandFoldedTurn !== undefined,
  });
}

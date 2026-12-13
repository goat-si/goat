// React hook for the unified 6-hook perceived-performance prewarm layer (L2-kit only).
// Zero useEffect / useMemo / useCallback so React Compiler & effect ratchets stay untouched.
import { useState } from "react";
import { createPrewarmIntentController, type PerceivedPerfHookId } from "~/lib/perceivedPerfPrewarm";
import { useStableCallback } from "./useStableCallback";

/** Hover/focus prewarm controller for single controls and lists (rail, settings nav, bot/thread sidebars, right-panel tabs). */
export function usePerceivedPerfPrewarmList<K extends string = string>(
  hook: PerceivedPerfHookId,
  onPrewarm: ((key: K) => void) | undefined,
  options?: { readonly delayMs?: number | undefined },
) {
  const trigger = useStableCallback((key: string) => {
    onPrewarm?.(key as K);
  });
  const [controller] = useState(() => createPrewarmIntentController(hook, trigger, options));
  return {
    containerProps: { ref: controller.attachContainer },
    cancel: controller.cancel,
    propsFor: (key: K, enabled = true) => controller.propsFor(key, enabled && onPrewarm !== undefined),
  };
}

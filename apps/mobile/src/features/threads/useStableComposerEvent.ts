import { useCallback, useLayoutEffect, useRef } from "react";

/** Keep composer callbacks stable while using the latest committed screen state on invocation. */
export function useStableComposerEvent<Args extends unknown[], Result>(
  fn: (...args: Args) => Result,
) {
  const current = useRef(fn);
  useLayoutEffect(() => {
    current.current = fn;
  }, [fn]);
  return useCallback((...args: Args) => current.current(...args), []);
}

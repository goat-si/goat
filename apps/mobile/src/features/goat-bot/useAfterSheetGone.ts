import { useEffect, useLayoutEffect, useRef } from "react";

/**
 * Holds where a sheet's row leads until the sheet has slid away; where the sheet reports no
 * dismissal (Android) it goes at once. The trip belongs to the scope it was held in and is dropped
 * when that scope changes, the screen under the sheet loses focus, the sheet closes manually, or
 * the screen unmounts. Ref-backed so synchronous iOS dismissals before a re-render never drop the trip.
 */
export function useAfterSheetGone(focused: boolean, reportsDismissal: boolean, scope: string) {
  const live = useRef({ focused, scope });
  // Taken synchronously, so a dismissal reported twice goes once.
  const trip = useRef<{ readonly scope: string; readonly go: () => void } | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Track live focus/scope and drop held trips on focus loss or scope change.
  useLayoutEffect(() => {
    live.current = { focused, scope };
    if (!focused || (trip.current !== null && trip.current.scope !== scope)) {
      trip.current = null;
    }
  }, [focused, scope]);
  // oxlint-disable-next-line goat/react-effect-budget -- A dismissal reported after the screen has gone must not navigate from it.
  useEffect(
    () => () => {
      trip.current = null;
    },
    [],
  );
  return {
    hold: (go: () => void) => {
      if (!reportsDismissal) return go();
      if (!live.current.focused) return;
      trip.current = { scope: live.current.scope, go };
    },
    cancel: () => {
      trip.current = null;
    },
    gone: () => {
      const pending = trip.current;
      trip.current = null;
      if (pending === null || !live.current.focused || pending.scope !== live.current.scope) return;
      pending.go();
    },
  };
}

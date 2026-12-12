import { useRef, useState } from "react";

/**
 * One send at a time while it waits to be admitted (#5628): `run` answers null without starting `admit` when another
 * send is already waiting, and `inFlight` stays true until that one settles. A composer holds its staged pasted-text
 * uploads while `inFlight`, since the waiting send may already name them.
 */
export function useSendInFlight(): {
  readonly inFlight: boolean;
  readonly run: <T>(admit: () => Promise<T>) => Promise<T | null>;
} {
  const busy = useRef(false);
  const [inFlight, setInFlight] = useState(false);
  const run = <T,>(admit: () => Promise<T>): Promise<T | null> => {
    if (busy.current) return Promise.resolve(null);
    busy.current = true;
    setInFlight(true);
    // A throw inside admit rejects this promise like a failed wait, and the hold ends either way.
    return new Promise<T>((resolve) => resolve(admit())).finally(() => {
      busy.current = false;
      setInFlight(false);
    });
  };
  return { inFlight, run };
}

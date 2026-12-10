import { useSyncExternalStore } from "react";
import { useAppActive } from "../lib/appState";
import { msUntilRelativeTimeChange, relativeTime } from "../lib/time";

// The React Compiler caches inline relativeTime calls on the timestamp alone.
export function RelativeTime(props: { timestamp: string }) {
  const active = useAppActive();
  const subscribe = (onChange: () => void) => {
    if (!active) return () => undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const schedule = () => {
      const delayMs = msUntilRelativeTimeChange(props.timestamp);
      if (delayMs === null) return;
      timer = setTimeout(() => {
        onChange();
        schedule();
      }, delayMs);
    };
    schedule();
    return () => clearTimeout(timer);
  };
  const getSnapshot = () => relativeTime(props.timestamp);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

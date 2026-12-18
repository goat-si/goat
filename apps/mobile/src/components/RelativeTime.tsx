import { useSyncExternalStore } from "react";
import { useAppActive } from "../lib/appState";
import { usePaneGate } from "../lib/paneVisibility";
import { msUntilRelativeTimeChange, relativeTime } from "../lib/time";

// The React Compiler caches inline relativeTime calls on the timestamp alone. The timer runs only
// while the app is active and the row's pane is shown; a returning pane reads the time once.
export function RelativeTime(props: { timestamp: string }) {
  const active = useAppActive();
  const pane = usePaneGate();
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
  return useSyncExternalStore(pane.gate(subscribe), getSnapshot, getSnapshot);
}

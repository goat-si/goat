// Keep listener order stable across renders by calling the latest committed handler through one subscription.
import { useEffect, useEffectEvent } from "react";

interface GlobalListenerOptions {
  /** Listen in the capture phase (default false). */
  readonly capture?: boolean;
  /** Listen only while true (default true). */
  readonly enabled?: boolean;
}

function useGlobalListener(
  target: "window" | "document",
  type: string,
  handler: (event: Event) => void,
  { capture = false, enabled = true }: GlobalListenerOptions,
): void {
  const onEvent = useEffectEvent(handler);
  useEffect(() => {
    if (!enabled) return;
    const node = target === "window" ? window : document;
    const listener = (event: Event) => onEvent(event);
    node.addEventListener(type, listener, capture);
    return () => node.removeEventListener(type, listener, capture);
  }, [target, type, capture, enabled]);
}

export function useWindowListener<K extends string>(
  type: K,
  handler: (event: K extends keyof WindowEventMap ? WindowEventMap[K] : Event) => void,
  options: GlobalListenerOptions = {},
): void {
  useGlobalListener("window", type, handler as (event: Event) => void, options);
}

export function useDocumentListener<K extends string>(
  type: K,
  handler: (event: K extends keyof DocumentEventMap ? DocumentEventMap[K] : Event) => void,
  options: GlobalListenerOptions = {},
): void {
  useGlobalListener("document", type, handler as (event: Event) => void, options);
}

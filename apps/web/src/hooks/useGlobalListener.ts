// Window and document event listeners kept for as long as a component is mounted (and enabled). The handler may change on
// every render: the listener is added once per target, type, phase and enabled state, and calls the handler of the last
// committed render, so a listener keeps its place among the other window or document listeners while the handler changes.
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

/** Calls `handler` for each `type` event on window while mounted and enabled. */
export function useWindowListener<K extends string>(
  type: K,
  handler: (event: K extends keyof WindowEventMap ? WindowEventMap[K] : Event) => void,
  options: GlobalListenerOptions = {},
): void {
  useGlobalListener("window", type, handler as (event: Event) => void, options);
}

/** Calls `handler` for each `type` event on document while mounted and enabled. */
export function useDocumentListener<K extends string>(
  type: K,
  handler: (event: K extends keyof DocumentEventMap ? DocumentEventMap[K] : Event) => void,
  options: GlobalListenerOptions = {},
): void {
  useGlobalListener("document", type, handler as (event: Event) => void, options);
}

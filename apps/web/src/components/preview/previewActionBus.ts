export type PreviewAction =
  | "toggle-panel"
  | "refresh"
  | "hard-reload"
  | "back"
  | "forward"
  | "focus-url"
  | "find"
  | "zoom-in"
  | "zoom-out"
  | "reset-zoom";

const desktopActions = new Map<string, PreviewAction>([
  ["preview.find", "find"],
  ["preview.focusUrl", "focus-url"],
  ["preview.zoomIn", "zoom-in"],
  ["preview.zoomOut", "zoom-out"],
  ["preview.resetZoom", "reset-zoom"],
]);

export const desktopPreviewAction = (action: string) => desktopActions.get(action);

const EVENT_NAME = "goat:preview-action";

interface PreviewActionDetail { readonly action: PreviewAction; readonly tab: string | undefined }

/** Sends an action to the visible Browser tab, or to one of several by its runtime id. */
export function dispatchPreviewAction(action: PreviewAction, tab?: string): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent<PreviewActionDetail>(EVENT_NAME, { detail: { action, tab } }));
}

export function subscribePreviewAction(listener: (action: PreviewAction, tab: string | undefined) => void): () => void {
  if (typeof window === "undefined") return () => {};
  const handler = (event: Event) => {
    const { action, tab } = (event as CustomEvent<PreviewActionDetail>).detail;
    listener(action, tab);
  };
  window.addEventListener(EVENT_NAME, handler);
  return () => window.removeEventListener(EVENT_NAME, handler);
}

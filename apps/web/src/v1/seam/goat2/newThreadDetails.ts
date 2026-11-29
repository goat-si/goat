// GOAT 2 seam (lane F, new-thread details card): what v1 ChatView shares between the thread details card and the header's
// thread panel control (ChatView.tsx:3295-3308 panelToggleControlProps, :3370 anchor, :4011-4016 the card's props): one
// popover handle, the card's presentation (inline in the canvas, or a popover when the canvas is too narrow) and the anchor.
import { useSyncExternalStore } from "react";
import type { ThreadPanelPresentation } from "../../rightPanelLayout";
import { PopoverCreateHandle } from "../../components/ui/popover";

export const NEW_THREAD_DETAILS_HANDLE = PopoverCreateHandle();
export const newThreadDetailsAnchor: { current: Element | null } = { current: null };
let presentation: ThreadPanelPresentation = "inline";
const listeners = new Set<() => void>();
export function setNewThreadDetailsPresentation(next: ThreadPanelPresentation) {
  if (next === presentation) return;
  presentation = next;
  for (const l of listeners) l();
}
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l); }; };
export function useNewThreadDetailsPresentation(): ThreadPanelPresentation {
  return useSyncExternalStore(subscribe, () => presentation, () => presentation);
}

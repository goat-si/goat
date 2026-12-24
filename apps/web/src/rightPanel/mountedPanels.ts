// Which threads' right panels a layout on this page can draw. A tab written to the panel store of any other thread is a
// click that does nothing (a popped-out thread, a bot's split thread pane), so an opener asks here first. The layouts
// that draw a panel say so (ThreadMode, Workspace's bot chat, ArtifactsMode), whether it is open or closed just now.
import { useEffect } from "react";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { rightPanelThreadRef } from "./rightPanelControls.ts";

const mounted = new Map<string, number>();

/** Says this thread's panel can be drawn until the returned release runs. */
export function holdMountedPanel(threadId: string): () => void {
  const key = scopedThreadKey(rightPanelThreadRef(threadId));
  mounted.set(key, (mounted.get(key) ?? 0) + 1);
  return () => {
    const left = (mounted.get(key) ?? 1) - 1;
    if (left > 0) mounted.set(key, left);
    else mounted.delete(key);
  };
}

export function isPanelMounted(threadId: string): boolean {
  return mounted.has(scopedThreadKey(rightPanelThreadRef(threadId)));
}

/** For the layout that draws this thread's panel; null while it draws none. */
export function useMountedPanel(threadId: string | null): void {
  // oxlint-disable-next-line goat/react-effect-budget -- Registers the panel this layout draws for as long as it is on screen.
  useEffect(() => (threadId === null ? undefined : holdMountedPanel(threadId)), [threadId]);
}

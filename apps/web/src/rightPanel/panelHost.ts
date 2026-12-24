// Which thread's right panel this window can show. A tab written for any other thread is a click that does nothing: a
// popped-out thread, the thread beside a Bot Chat, a worker's panel, a file window and the Inbox have no panel of their
// own. The main workspace and the popout page each install one host; openers ask it when the person clicks
// (openPanelTab.ts), so the answer is never a stale render's.
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import type { ScopedThreadRef } from "@goat2/contracts";

export interface RightPanelHost {
  /** The thread whose panel this window shows or can open now; null where it has none. */
  readonly panelRef: () => ScopedThreadRef | null;
  /** Shows that panel. The thread view follows the store by itself; Bot Chat swaps its overview for it. */
  readonly reveal: () => void;
  /** What the person is looking at: `key` changes when they go elsewhere, `panel` says that panel is on screen. */
  readonly view: () => { readonly key: string; readonly panel: boolean };
  /** Shows this thread with its panel in the app's main window. */
  readonly openThread: (ref: ScopedThreadRef) => void;
}

let installed: RightPanelHost | null = null;

export function installRightPanelHost(host: RightPanelHost): () => void {
  installed = host;
  return () => {
    if (installed === host) installed = null;
  };
}

export function rightPanelHost(): RightPanelHost | null {
  return installed;
}

/** Whether a tab opened for this thread can be seen in this window. A component drawn without a host assumes so. */
export function canShowRightPanel(ref: ScopedThreadRef): boolean {
  if (installed === null) return true;
  const shown = installed.panelRef();
  return shown !== null && scopedThreadKey(shown) === scopedThreadKey(ref);
}

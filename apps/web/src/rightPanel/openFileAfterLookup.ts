// A chat link that names a file loosely ("http.ts", "cloud/http.ts") is looked up in the workspace before its tab opens.
// The search can take seconds on a large folder, or never answer while the machine is away, and the click showed nothing
// until then. After a short wait the tab opens on the path as written; the match takes that tab's place when it arrives.
import type { ScopedThreadRef } from "@goat2/contracts";
import { closeReservedTab, reserveBrowserTab } from "../auth/browserTab.ts";
import { threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { openFileTab } from "./openPanelTab.ts";
import { canShowRightPanel, rightPanelHost } from "./panelHost.ts";

const LOOKUP_GRACE_MS = 400;
/** A window opened for the file cannot change its path later, so it waits longer for the match. */
const WINDOW_LOOKUP_MS = 1_000;

export async function openFileAfterLookup(input: {
  readonly panelRef: ScopedThreadRef;
  /** The panel path of the link as written. */
  readonly written: string;
  readonly line: number | undefined;
  /** The panel path of the file the search found, or null. */
  readonly lookup: Promise<string | null>;
  /** False once a newer link click took over. */
  readonly isLatest: () => boolean;
}): Promise<void> {
  const { panelRef, written, line, lookup, isLatest } = input;
  if (!canShowRightPanel(panelRef)) {
    // A browser opens a tab only during the click, so it is opened now and pointed at the file once that is known.
    const tab = threadPopoutsBridge() === null ? reserveBrowserTab() : null;
    const waited = new Promise<null>((resolve) => setTimeout(() => resolve(null), WINDOW_LOOKUP_MS));
    const found = await Promise.race([lookup.catch(() => null), waited]);
    if (isLatest()) openFileTab(panelRef, found ?? written, line, tab);
    else closeReservedTab(tab);
    return;
  }
  // The person may go to another thread while the search runs: the tab is then kept for this one, and nothing opens there.
  const openHere = (path: string, replacing?: string | null) => {
    useRightPanelStore.getState().openFile(panelRef, path, line, replacing);
    if (canShowRightPanel(panelRef)) rightPanelHost()?.reveal();
  };
  const panel = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, panelRef);
  // Another tab the person opens or picks while the search runs, or a panel they close, is where they want to be.
  const clicked = panel();
  const view = () => (canShowRightPanel(panelRef) ? rightPanelHost()?.view() : undefined);
  const clickedView = view();
  // In Bot Chat the panel shares its place with the overview, a worker and a thread beside the chat.
  const wentElsewhere = () => view() !== undefined && view()?.key !== clickedView?.key;
  const stillHere = () => isLatest() && !wentElsewhere() && panel().activeSurfaceId === clicked.activeSurfaceId && panel().isOpen === clicked.isOpen;
  let early: { readonly surfaceId: string | null; readonly added: boolean } | null = null;
  const timer = setTimeout(() => {
    if (!stillHere()) return;
    const before = new Set(panel().surfaces.map((surface) => surface.id));
    openHere(written);
    const surfaceId = panel().activeSurfaceId;
    early = { surfaceId, added: surfaceId !== null && !before.has(surfaceId as never) };
  }, LOOKUP_GRACE_MS);
  const match = await lookup.catch(() => null).finally(() => clearTimeout(timer));
  if (!isLatest()) return;
  const opened = early as { readonly surfaceId: string | null; readonly added: boolean } | null;
  if (opened === null) {
    if (!stillHere()) return;
    openHere(match ?? written);
    return;
  }
  // The person closed the tab or went elsewhere meanwhile: a late answer never moves them.
  if (match === null || match === written || view()?.panel === false || !panel().isOpen || panel().activeSurfaceId !== opened.surfaceId) return;
  openHere(match, opened.added ? opened.surfaceId : null);
}

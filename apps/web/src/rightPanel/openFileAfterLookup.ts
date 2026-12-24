// A chat link that names a file loosely ("http.ts", "cloud/http.ts") is looked up in the workspace before its tab opens.
// The search can take seconds on a large folder, or never answer while the machine is away, and the click showed nothing
// until then. After a short wait the tab opens on the path as written; the match takes that tab's place when it arrives.
import type { ScopedThreadRef } from "@goat2/contracts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";

const LOOKUP_GRACE_MS = 400;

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
  const revision = () => useRightPanelStore.getState().getUserActionRevision(panelRef);
  // Another tab the person opens, picks or closes while the search runs is where they want to be.
  const clickedAt = revision();
  const stillHere = () => isLatest() && revision() === clickedAt;
  const panel = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, panelRef);
  let early: { readonly surfaceId: string | null; readonly added: boolean } | null = null;
  const timer = setTimeout(() => {
    if (!stillHere()) return;
    const before = new Set(panel().surfaces.map((surface) => surface.id));
    useRightPanelStore.getState().openFile(panelRef, written, line);
    const surfaceId = panel().activeSurfaceId;
    early = { surfaceId, added: surfaceId !== null && !before.has(surfaceId as never) };
  }, LOOKUP_GRACE_MS);
  const match = await lookup.catch(() => null).finally(() => clearTimeout(timer));
  if (!isLatest()) return;
  const opened = early as { readonly surfaceId: string | null; readonly added: boolean } | null;
  if (opened === null) {
    if (!stillHere()) return;
    useRightPanelStore.getState().openFile(panelRef, match ?? written, line);
    return;
  }
  // The person closed the tab or went elsewhere meanwhile: a late answer never moves them.
  if (match === null || match === written || !panel().isOpen || panel().activeSurfaceId !== opened.surfaceId) return;
  useRightPanelStore.getState().openFile(panelRef, match, line, opened.added ? opened.surfaceId : null);
}

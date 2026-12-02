// Seam (P3-S / code-mode & screen-run decorations, owner exception 2026-12-01):
// renders Universal Code Mode inner calls, Screen Run safe metadata strip, and screen-cell
// thumbnails beneath the adapted v1 TimelineWorkEntryRow without editing the lifted row file.
import { ScreenCellThumbnails as ScreenCellThumbnailStrip } from "../../goat2/timeline/screenCellThumbnails.tsx";
import { CodeModeInnerCallsCard } from "./CodeModeInnerCallsCard.tsx";
import { ScreenRunMetaStrip } from "./ScreenRunMetaStrip.tsx";

export function ScreenCellThumbnails({ itemId, expanded = false }: { readonly itemId: string | undefined; readonly expanded?: boolean }) {
  return (
    <>
      <CodeModeInnerCallsCard itemId={itemId} />
      <ScreenRunMetaStrip itemId={itemId} expanded={expanded} />
      <ScreenCellThumbnailStrip itemId={itemId} />
    </>
  );
}

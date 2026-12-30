import { ScreenCellThumbnails as ScreenCellThumbnailStrip } from "../../timeline/screenCellThumbnails.tsx";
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

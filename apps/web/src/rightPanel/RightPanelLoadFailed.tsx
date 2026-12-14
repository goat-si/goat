// The thread right panel's chunk did not load (deferredSurface `failed`). Every thread view mounts the panel, open or
// not, so this stays out of the way while the panel is closed and says what happened, with a retry, when it is open.
import { webT } from "../i18n/index";
import { useThreadRightPanel } from "./rightPanelControls.ts";
import type { V1ThreadRightPanelProps } from "./V1ThreadRightPanel.tsx";

export function RightPanelLoadFailed({ threadId, fullPane, back, retry }: V1ThreadRightPanelProps & { readonly retry: () => void }) {
  const panel = useThreadRightPanel(threadId, fullPane === true);
  if (!panel.open) return null;
  return (
    <div data-right-panel-load-failed="" role="alert" className="flex min-w-0 flex-1 flex-col items-center justify-center gap-3 px-6 text-center text-muted-foreground text-sm">
      {back && <button type="button" className="goat2-btn" onClick={back.onClick}>{back.label}</button>}
      <p className="m-0">{webT("app.chunkLoadFailed")}</p>
      <button type="button" className="goat2-btn" onClick={retry}>{webT("app.errorBoundary.tryAgain")}</button>
    </div>
  );
}

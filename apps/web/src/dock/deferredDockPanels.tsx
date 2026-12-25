// What the needs-you dock draws inside its drawer, one chunk (#7115): a page never opens with a request, since a request
// counts only once its thread caught up with the host. The hook keeps every decision (what is active, whether the input
// takes text, what a submit sends), and the drawer with its queue header is there at once; the panel follows. When the chunk did not load, the drawer says so with a retry, so a request is never invisible.
// markdownPrewarm.ts loads the chunk when the page is idle.
import type { ComponentProps, ComponentType } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface, type DeferredSurfaceOptions } from "../deferredSurface.ts";
import type * as Panels from "./dockPanels.ts";

type PanelName = keyof typeof Panels;
type PanelProps<Name extends PanelName> = ComponentProps<(typeof Panels)[Name]>;

/** One retry brings back every panel: an approval's buttons fail beside it without a notice of their own. */
function PanelsLoadFailed({ retry }: { readonly retry: () => void }) {
  return (
    <DeferredLoadFailedNotice
      retry={() => {
        retry();
        for (const panel of DOCK_PANELS) panel.preload().catch(() => undefined);
      }}
    />
  );
}

function dockPanel<Name extends PanelName>(name: Name, failed: ComponentType<{ readonly retry: () => void }> = PanelsLoadFailed) {
  const options: DeferredSurfaceOptions<PanelProps<Name>> = { failed: failed as ComponentType<PanelProps<Name> & { readonly retry: () => void }> };
  return deferredSurface<PanelProps<Name>>(
    () => import("./dockPanels.ts").then((panels) => panels[name] as unknown as ComponentType<PanelProps<Name>>),
    options,
  );
}

export const ComposerPendingApprovalPanel = dockPanel("ComposerPendingApprovalPanel");
/** The same row's buttons: the panel beside them already offers the retry. */
export const ComposerPendingApprovalActions = dockPanel("ComposerPendingApprovalActions", () => null);
export const ComposerPendingUserInputPanel = dockPanel("ComposerPendingUserInputPanel");
export const HandoffCard = dockPanel("HandoffCard");
export const ComputerUseApprovalDock = dockPanel("ComputerUseApprovalDock");
export const ComputerUsePermissionDock = dockPanel("ComputerUsePermissionDock");
export const ComputerUseResumeDock = dockPanel("ComputerUseResumeDock");

export const DOCK_PANELS = [
  ComposerPendingApprovalPanel, ComposerPendingApprovalActions, ComposerPendingUserInputPanel, HandoffCard,
  ComputerUseApprovalDock, ComputerUsePermissionDock, ComputerUseResumeDock,
];

// GOAT 2 seam (lane F, new-thread details card): the header's thread panel control for the new thread, v1's
// PanelLayoutControls (lifted) with only the thread panel toggle, as v1 ChatHeader draws it from panelToggleControlProps
// (ChatView.tsx:3295-3308): inline it shows or hides the card in the canvas; when the canvas is too narrow it opens the
// card as a popover through the shared handle.
import type { ThreadId } from "@goat2/contracts";
import { PanelLayoutControls } from "./components/chat/PanelLayoutControls";
import { selectThreadPanelOpen, useRightPanelStore } from "./rightPanelStore";
import { useCloudDraft } from "./cloud-agents/cloudDraftStore.ts";
import { V1Boundary } from "./V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { GOAT2_NEW_THREAD_DRAFT_ID, useNewThreadDraft } from "./newThreadDraft";
import { NEW_THREAD_DETAILS_HANDLE, newThreadDetailsAnchor, useNewThreadDetailsPresentation } from "./newThreadDetails";
import { useThreadRightPanel } from "./rightPanel/rightPanelControls.ts";
import { useThreadTerminalDrawer } from "./V1ThreadTerminal";

const DRAFT_REF = { environmentId: GOAT2_ENVIRONMENT_ID, threadId: GOAT2_NEW_THREAD_DRAFT_ID as ThreadId };

export function NewThreadDetailsToggle() {
  const presentation = useNewThreadDetailsPresentation();
  const open = useRightPanelStore((s) => selectThreadPanelOpen(s.threadPanelVisibilityByThreadKey, DRAFT_REF, presentation));
  const terminalDrawer = useThreadTerminalDrawer(null, null);
  const rightPanel = useThreadRightPanel(null);
  const draft = useNewThreadDraft();
  const inCloud = useCloudDraft().target !== null;
  if (draft.machine || inCloud) return null;
  return (
    <V1Boundary data-new-thread-details-toggle="" style={{ display: "flex", alignItems: "center" }}>
      {/* The card's popover anchors to the chat column's header row, as v1 anchors it to the chat header
          (ChatView.tsx:3370): the panel popup's width is capped by the anchor's (popover.tsx:81). */}
      <span ref={(el) => { newThreadDetailsAnchor.current = el?.closest("[data-topbar]") ?? el; }} style={{ display: "flex", alignItems: "center" }}>
        <PanelLayoutControls
          showThreadPanelControl
          showTerminalControl={false}
          showRightPanelControl={false}
          terminalAvailable={terminalDrawer.available}
          terminalOpen={terminalDrawer.open}
          terminalShortcutLabel={terminalDrawer.shortcutLabel}
          threadPanelOpen={open}
          threadPanelPresentation={presentation}
          threadPanelPopoverHandle={NEW_THREAD_DETAILS_HANDLE}
          threadPanelShortcutLabel={null}
          rightPanelAvailable
          rightPanelOpen={rightPanel.open}
          rightPanelShortcutLabel={null}
          onToggleTerminal={terminalDrawer.toggle}
          onToggleThreadPanel={() => useRightPanelStore.getState().setThreadPanelOpen(DRAFT_REF, presentation, !open)}
          onToggleRightPanel={rightPanel.toggle}
        />
      </span>
    </V1Boundary>
  );
}

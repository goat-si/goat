// GOAT 2 seam (lane F, new-thread details card): the header's thread panel control for the new thread, v1's
// PanelLayoutControls (lifted) with only the thread panel toggle, as v1 ChatHeader draws it from panelToggleControlProps
// (ChatView.tsx:3295-3308): inline it shows or hides the card in the canvas; when the canvas is too narrow it opens the
// card as a popover through the shared handle.
import type { ThreadId } from "@goat/contracts";
import { PanelLayoutControls } from "../../components/chat/PanelLayoutControls";
import { selectThreadPanelOpen, useRightPanelStore } from "../../rightPanelStore";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { GOAT2_NEW_THREAD_DRAFT_ID } from "./newThreadDraft";
import { NEW_THREAD_DETAILS_HANDLE, newThreadDetailsAnchor, useNewThreadDetailsPresentation } from "./newThreadDetails";

const DRAFT_REF = { environmentId: GOAT2_ENVIRONMENT_ID, threadId: GOAT2_NEW_THREAD_DRAFT_ID as ThreadId };
const noop = () => {};

export function NewThreadDetailsToggle() {
  const presentation = useNewThreadDetailsPresentation();
  const open = useRightPanelStore((s) => selectThreadPanelOpen(s.threadPanelVisibilityByThreadKey, DRAFT_REF, presentation));
  return (
    <V1Boundary data-new-thread-details-toggle="" style={{ display: "flex", alignItems: "center" }}>
      {/* The card's popover anchors to the chat column's header row, as v1 anchors it to the chat header
          (ChatView.tsx:3370): the panel popup's width is capped by the anchor's (popover.tsx:81). */}
      <span ref={(el) => { newThreadDetailsAnchor.current = el?.closest("[data-window-controls]")?.parentElement?.querySelector("[data-topbar]") ?? el; }} style={{ display: "flex", alignItems: "center" }}>
        <PanelLayoutControls
          showThreadPanelControl
          showTerminalControl={false}
          showRightPanelControl={false}
          terminalAvailable={false}
          terminalOpen={false}
          terminalShortcutLabel={null}
          threadPanelOpen={open}
          threadPanelPresentation={presentation}
          threadPanelPopoverHandle={NEW_THREAD_DETAILS_HANDLE}
          threadPanelShortcutLabel={null}
          rightPanelAvailable={false}
          rightPanelOpen={false}
          rightPanelShortcutLabel={null}
          onToggleTerminal={noop}
          onToggleThreadPanel={() => useRightPanelStore.getState().setThreadPanelOpen(DRAFT_REF, presentation, !open)}
          onToggleRightPanel={noop}
        />
      </span>
    </V1Boundary>
  );
}

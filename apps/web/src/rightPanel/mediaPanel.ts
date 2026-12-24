// Media Studio: a chat's generated image or video in the right panel beside it (rightPanelStore kind "media").
import { useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "./rightPanelControls.ts";

/** panelThreadId: the thread whose panel shows it; threadId: the thread that made it. */
export function openMediaInThreadPanel(panelThreadId: string, threadId: string, tab: { readonly attachmentId: string; readonly title: string }): void {
  useRightPanelStore.getState().openMedia(rightPanelThreadRef(panelThreadId), { threadId, attachmentId: tab.attachmentId, title: tab.title });
}

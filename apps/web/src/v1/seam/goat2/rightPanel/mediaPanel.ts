// Media Studio: a chat's generated image or video in that thread's right panel (rightPanelStore kind "media").
import { useRightPanelStore } from "../../../rightPanelStore.ts";
import { rightPanelThreadRef } from "./rightPanelControls.ts";

export function openMediaInThreadPanel(threadId: string, tab: { readonly attachmentId: string; readonly title: string }): void {
  useRightPanelStore.getState().openMedia(rightPanelThreadRef(threadId), { threadId, attachmentId: tab.attachmentId, title: tab.title });
}

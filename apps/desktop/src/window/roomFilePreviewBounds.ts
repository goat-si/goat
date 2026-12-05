import * as Electron from "electron";
import { ROOM_FILE_PREVIEW_WIDTH_CHANNEL } from "../ipc/channels.ts";
import { isSameOriginRendererNavigation } from "./rendererNavigation.ts";

export function attachRoomFilePreviewBounds(
  window: Electron.BrowserWindow,
  applicationUrl: string,
) {
  let previewRequested = false;
  let boundsBeforePreview: Electron.Rectangle | null = null;
  function setRoomFilePreviewOpen(open: boolean) {
    previewRequested = open;
    if (
      window.isDestroyed() ||
      window.isMaximized() ||
      window.isFullScreen() ||
      window.isMinimized()
    )
      return;
    if (!open) {
      if (boundsBeforePreview) window.setBounds(boundsBeforePreview);
      boundsBeforePreview = null;
      return;
    }
    if (boundsBeforePreview) return;
    const bounds = window.getBounds();
    const area = Electron.screen.getDisplayMatching(bounds).workArea;
    const width = Math.min(bounds.width + 384, area.width);
    if (width <= bounds.width) return;
    boundsBeforePreview = bounds;
    window.setBounds({
      ...bounds,
      width,
      x: Math.max(area.x, Math.min(bounds.x, area.x + area.width - width)),
    });
  }
  window.webContents.on("ipc-message", (event, channel, open: unknown) => {
    if (
      channel === ROOM_FILE_PREVIEW_WIDTH_CHANNEL &&
      event.senderFrame === window.webContents.mainFrame &&
      typeof open === "boolean" &&
      isSameOriginRendererNavigation({
        applicationUrl,
        navigationUrl: window.webContents.getURL(),
      })
    ) {
      setRoomFilePreviewOpen(open);
    }
  });
  return {
    get normalBounds() {
      return boundsBeforePreview;
    },
    refresh: () => setRoomFilePreviewOpen(previewRequested),
    close: () => setRoomFilePreviewOpen(false),
  };
}

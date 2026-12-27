// Tells the window that saved a file where the person put it, so it can offer the folder.
import { IPC_CHANNELS } from "../ipcChannels.ts";

interface SavedItem {
  getURL(): string;
  getSavePath(): string;
  once(event: "done", listener: (event: unknown, state: string) => void): unknown;
}
interface SavingContents {
  isDestroyed(): boolean;
  send(channel: string, payload: { readonly url: string; readonly path: string }): void;
}
interface DownloadSession {
  on(event: "will-download", listener: (event: unknown, item: SavedItem, contents: SavingContents | null) => void): unknown;
}

/** Electron's own Save dialog still asks for the place. A canceled or failed save says nothing. */
export function announceSavedDownloads(session: DownloadSession): void {
  session.on("will-download", (_event, item, contents) => {
    item.once("done", (_done, state) => {
      const path = item.getSavePath();
      if (state !== "completed" || path === "" || contents === null || contents.isDestroyed()) return;
      contents.send(IPC_CHANNELS.DOWNLOAD_SAVED, { url: item.getURL(), path });
    });
  });
}

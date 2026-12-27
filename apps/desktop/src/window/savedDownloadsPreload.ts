// The preload half of savedDownloads.ts: the window hears where a download was saved.
interface SavedDownload {
  readonly url: string;
  readonly path: string;
}
type SavedListener = (event: unknown, saved: SavedDownload) => void;
interface DownloadIpc {
  on(channel: string, listener: SavedListener): unknown;
  removeListener(channel: string, listener: SavedListener): unknown;
}

const CHANNEL = "goat2:download-saved";

export function savedDownloadsBridge(ipc: DownloadIpc) {
  return {
    onDownloadSaved: (listener: (saved: SavedDownload) => void): (() => void) => {
      const wrapped: SavedListener = (_event, saved) => listener(saved);
      ipc.on(CHANNEL, wrapped);
      return () => ipc.removeListener(CHANNEL, wrapped);
    },
  };
}

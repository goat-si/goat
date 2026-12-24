// Quiet browser downloads pill + popover backed by previewBridge.downloads (B-P1-1).
// Ref-counted external store + useSyncExternalStore (0 useEffect hooks); renders null when idle.
import { useState, useSyncExternalStore } from "react";
import { DownloadIcon, FolderOpenIcon, XIcon } from "../components/solar/index.tsx";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { toastManager } from "../components/ui/toast";
import {
  previewBridge,
  type Goat2PreviewDownloadRecord,
  type Goat2PreviewDownloadsBridge,
} from "../components/preview/previewBridge";
import { useWebT } from "../i18n/index";

const EMPTY_DOWNLOADS: ReadonlyArray<Goat2PreviewDownloadRecord> = [];

interface DownloadsStore {
  readonly listeners: Set<() => void>;
  records: ReadonlyArray<Goat2PreviewDownloadRecord>;
  dismissedIds: Set<string>;
  activeBridge: Goat2PreviewDownloadsBridge | null;
  offUpdate: (() => void) | null;
  generation: number;
}

const store: DownloadsStore = {
  listeners: new Set(),
  records: EMPTY_DOWNLOADS,
  dismissedIds: new Set(),
  activeBridge: null,
  offUpdate: null,
  generation: 0,
};

function notify(): void {
  for (const listener of store.listeners) listener();
}

function sortDownloads(
  records: ReadonlyArray<Goat2PreviewDownloadRecord>,
): ReadonlyArray<Goat2PreviewDownloadRecord> {
  if (records.length === 0) return EMPTY_DOWNLOADS;
  return [...records].toSorted((a, b) => b.startedAt - a.startedAt);
}

function upsertDownload(record: Goat2PreviewDownloadRecord): void {
  if (record.state === "progressing") {
    store.dismissedIds.delete(record.id);
  }
  const filtered = store.records.filter((item) => item.id !== record.id);
  filtered.push(record);
  store.records = sortDownloads(filtered).slice(0, 20);
  notify();
}

function detachBridge(): void {
  store.generation += 1;
  store.offUpdate?.();
  store.offUpdate = null;
  store.activeBridge = null;
}

function attachBridge(bridge: Goat2PreviewDownloadsBridge | null): void {
  if (store.activeBridge === bridge) return;
  detachBridge();
  if (!bridge) {
    if (store.records.length > 0) {
      store.records = EMPTY_DOWNLOADS;
      notify();
    }
    return;
  }
  store.activeBridge = bridge;
  const gen = ++store.generation;
  store.offUpdate = bridge.onUpdate((record) => {
    if (store.generation !== gen) return;
    upsertDownload(record);
  });
  void Promise.resolve(bridge.list()).then(
    (items) => {
      if (store.generation !== gen || !Array.isArray(items)) return;
      for (const item of items) upsertDownload(item);
    },
    () => undefined,
  );
}

function resolveDefaultDownloadsBridge(): Goat2PreviewDownloadsBridge | null {
  return previewBridge?.downloads ?? null;
}

const NOOP_SUBSCRIBE = () => () => undefined;
const subscribeCache = new WeakMap<Goat2PreviewDownloadsBridge, (listener: () => void) => () => void>();

function subscribeForDownloadsBridge(
  bridge: Goat2PreviewDownloadsBridge | null,
): (listener: () => void) => () => void {
  if (!bridge) return NOOP_SUBSCRIBE;
  let fn = subscribeCache.get(bridge);
  if (!fn) {
    fn = (listener) => {
      store.listeners.add(listener);
      attachBridge(bridge);
      return () => {
        store.listeners.delete(listener);
        if (store.listeners.size === 0) detachBridge();
      };
    };
    subscribeCache.set(bridge, fn);
  }
  return fn;
}

function getDownloadsSnapshot(): ReadonlyArray<Goat2PreviewDownloadRecord> {
  return store.records;
}

function getEmptyDownloadsSnapshot(): ReadonlyArray<Goat2PreviewDownloadRecord> {
  return EMPTY_DOWNLOADS;
}

function useBrowserDownloads(
  explicitBridge?: Goat2PreviewDownloadsBridge | null,
): ReadonlyArray<Goat2PreviewDownloadRecord> {
  const bridge = explicitBridge !== undefined ? explicitBridge : resolveDefaultDownloadsBridge();
  return useSyncExternalStore(
    subscribeForDownloadsBridge(bridge),
    getDownloadsSnapshot,
    getEmptyDownloadsSnapshot,
  );
}

/** Reset module-level downloads store between unit tests. */
export function resetBrowserDownloadsStoreForTests(): void {
  detachBridge();
  store.records = EMPTY_DOWNLOADS;
  store.dismissedIds.clear();
  notify();
}

/**
 * Headless root subscriber mounted in Goat2BrowserHost (R3-A-P2-1) so closing or switching away
 * from the right-panel Browser tab keeps `downloads.onUpdate` attached and retains active/completed
 * download records across tab unmounts without re-rendering hosted webviews.
 */
export function BrowserDownloadsTracker(props: {
  readonly bridge?: Goat2PreviewDownloadsBridge | null;
}) {
  useBrowserDownloads(props.bridge);
  return null;
}

function formatProgress(record: Goat2PreviewDownloadRecord): string | null {
  if (record.state !== "progressing") return null;
  if (record.totalBytes > 0) {
    const pct = Math.min(100, Math.max(0, Math.round((record.receivedBytes / record.totalBytes) * 100)));
    return `${pct}%`;
  }
  if (record.receivedBytes > 0) {
    const kb = Math.max(1, Math.round(record.receivedBytes / 1024));
    return `${kb} KB`;
  }
  return null;
}

export function BrowserDownloadPill(props: {
  readonly bridge?: Goat2PreviewDownloadsBridge | null;
  readonly onRevealArtifact?: ((savePath: string) => Promise<void>) | undefined;
}) {
  const t = useWebT();
  const records = useBrowserDownloads(props.bridge);
  const [dismissedTick, setDismissedTick] = useState(0);
  void dismissedTick;
  const visibleRecords = records.filter(
    (record) => record.state === "progressing" || !store.dismissedIds.has(record.id),
  );
  if (visibleRecords.length === 0) return null;

  const bridge = props.bridge !== undefined ? props.bridge : resolveDefaultDownloadsBridge();
  const reveal = props.onRevealArtifact ?? previewBridge?.revealArtifact;
  const active = visibleRecords.filter((record) => record.state === "progressing");
  const primaryProgress = active.length === 1 && active[0] ? formatProgress(active[0]) : null;
  const pillLabel =
    active.length > 0
      ? (primaryProgress ?? String(active.length))
      : String(visibleRecords.length);

  const handleCancel = (downloadId: string) => {
    if (!bridge) return;
    void Promise.resolve(bridge.cancel(downloadId)).catch((error) => {
      const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
      toastManager.add({
        type: "error",
        title: t("browser.downloads.cancelFailed"),
        description: detail,
      });
    });
  };

  const handleReveal = (savePath: string) => {
    if (!reveal || !savePath) return;
    void Promise.resolve(reveal(savePath)).catch(() => undefined);
  };

  const handleDismiss = (downloadId: string) => {
    store.dismissedIds.add(downloadId);
    setDismissedTick((value) => value + 1);
    notify();
  };

  return (
    <Popover>
      <PopoverTrigger
        render={
          <button
            type="button"
            data-browser-downloads-pill=""
            aria-label={t("browser.downloads.aria")}
            className="flex h-6 shrink-0 items-center gap-1 rounded-full px-2 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
          />
        }
      >
        <DownloadIcon aria-hidden="true" className="size-3.5 shrink-0" />
        <span className="tabular-nums">{pillLabel}</span>
      </PopoverTrigger>
      <PopoverPopup align="end" sideOffset={6} padding="none" className="w-72 p-2">
        <div data-browser-downloads-popover="" className="space-y-1">
          <div className="px-1.5 py-0.5 text-[length:max(12px,0.75rem)] font-medium text-muted-foreground">
            {t("browser.downloads.title")}
          </div>
          {visibleRecords.map((record) => {
            const progress = formatProgress(record);
            const statusText =
              record.state === "progressing"
                ? (progress ?? t("browser.downloads.inProgress"))
                : record.state === "completed"
                  ? t("browser.downloads.completed")
                  : record.state === "cancelled"
                    ? t("browser.downloads.cancelled")
                    : t("browser.downloads.interrupted");
            return (
              <div
                key={record.id}
                data-download-row={record.id}
                className="flex items-center gap-2 rounded-lg px-1.5 py-1.5 text-[length:max(12px,0.75rem)] hover:bg-accent/50"
              >
                <div className="min-w-0 flex-1">
                  <div className="truncate font-medium text-foreground">{record.filename || record.url}</div>
                  <div className="text-[length:max(12px,0.75rem)] tabular-nums text-muted-foreground">{statusText}</div>
                </div>
                {record.state === "progressing" ? (
                  <button
                    type="button"
                    data-download-cancel={record.id}
                    aria-label={t("browser.downloads.cancel")}
                    onClick={() => handleCancel(record.id)}
                    className="flex size-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                  >
                    <XIcon aria-hidden="true" className="size-3.5" />
                  </button>
                ) : (
                  <div className="flex shrink-0 items-center gap-0.5">
                    {record.state === "completed" && record.savePath && reveal ? (
                      <button
                        type="button"
                        data-download-reveal={record.id}
                        aria-label={t("browser.downloads.reveal")}
                        onClick={() => handleReveal(record.savePath)}
                        className="flex size-6 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                      >
                        <FolderOpenIcon aria-hidden="true" className="size-3.5" />
                      </button>
                    ) : null}
                    <button
                      type="button"
                      data-download-dismiss={record.id}
                      aria-label={t("browser.downloads.dismiss")}
                      onClick={() => handleDismiss(record.id)}
                      className="flex size-6 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                    >
                      <XIcon aria-hidden="true" className="size-3.5" />
                    </button>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </PopoverPopup>
    </Popover>
  );
}

// Bounded 5 s FIFO correlation window linking CDP `Page.downloadWillBegin` events
// to `chrome.downloads.onCreated` download items.

import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";

export const DOWNLOAD_CORRELATION_WINDOW_MS = 5_000;
const MAX_PENDING_CORRELATIONS = 64;
const MAX_MATCHED_DOWNLOADS = 128;

export interface PendingCdpDownload {
  readonly tabId: number;
  readonly guid?: string;
  readonly url: string;
  readonly suggestedFilename: string;
  readonly recordedAtMs: number;
}

export interface CorrelatedDownloadRecord {
  readonly downloadId: number;
  readonly tabId: number;
  readonly guid?: string;
  readonly suggestedFilename: string;
  readonly correlatedAtMs: number;
}

function normalizeUrlForCorrelation(rawUrl: string | undefined): string {
  if (!rawUrl) return "";
  return rawUrl.trim();
}

function extractBasename(rawPath: string | undefined): string {
  if (!rawPath) return "";
  const normalized = rawPath.replace(/\\/gu, "/");
  const segments = normalized.split("/").filter((s) => s.length > 0);
  return (segments[segments.length - 1] ?? "").trim().toLowerCase();
}

export class DownloadCorrelationWindow {
  private readonly clock: ClockAdapter;
  private readonly windowMs: number;
  private readonly pendingQueue: PendingCdpDownload[] = [];
  private readonly matchedByDownloadId = new Map<number, CorrelatedDownloadRecord>();

  constructor(
    clock: ClockAdapter = SYSTEM_CLOCK,
    windowMs: number = DOWNLOAD_CORRELATION_WINDOW_MS,
  ) {
    this.clock = clock;
    this.windowMs = windowMs;
  }

  /**
   * Enqueue a CDP `Page.downloadWillBegin` notification into the bounded 5 s FIFO queue.
   */
  recordDownloadWillBegin(params: {
    readonly tabId: number;
    readonly guid?: string;
    readonly url?: string;
    readonly suggestedFilename?: string;
  }): void {
    this.pruneExpired();
    if (this.pendingQueue.length >= MAX_PENDING_CORRELATIONS) {
      this.pendingQueue.shift();
    }
    this.pendingQueue.push({
      tabId: params.tabId,
      ...(params.guid !== undefined ? { guid: params.guid } : {}),
      url: normalizeUrlForCorrelation(params.url),
      suggestedFilename: extractBasename(params.suggestedFilename),
      recordedAtMs: this.clock.monoNow(),
    });
  }

  /**
   * Correlate a `chrome.downloads.onCreated` DownloadItem against the bounded 5 s FIFO window.
   * Priority in FIFO order:
   * 1. Exact URL match against `item.url` or `item.finalUrl`.
   * 2. Exact basename match against `suggestedFilename` (handles 302 redirect URL changes).
   */
  correlateCreatedDownload(item: {
    readonly id: number;
    readonly url?: string;
    readonly finalUrl?: string;
    readonly filename?: string;
  }): CorrelatedDownloadRecord | undefined {
    this.pruneExpired();
    if (this.pendingQueue.length === 0) {
      return undefined;
    }

    const itemUrl = normalizeUrlForCorrelation(item.url);
    const itemFinalUrl = normalizeUrlForCorrelation(item.finalUrl);
    const itemBase = extractBasename(item.filename);

    let matchIdx = -1;
    if (itemUrl.length > 0 || itemFinalUrl.length > 0) {
      matchIdx = this.pendingQueue.findIndex(
        (entry) =>
          entry.url.length > 0 &&
          (entry.url === itemUrl || (itemFinalUrl.length > 0 && entry.url === itemFinalUrl)),
      );
    }

    if (matchIdx === -1 && itemBase.length > 0) {
      matchIdx = this.pendingQueue.findIndex(
        (entry) => entry.suggestedFilename.length > 0 && entry.suggestedFilename === itemBase,
      );
    }

    if (matchIdx === -1) {
      return undefined;
    }

    const [matched] = this.pendingQueue.splice(matchIdx, 1);
    if (!matched) {
      return undefined;
    }

    if (this.matchedByDownloadId.size >= MAX_MATCHED_DOWNLOADS) {
      const oldestKey = this.matchedByDownloadId.keys().next().value;
      if (oldestKey !== undefined) {
        this.matchedByDownloadId.delete(oldestKey);
      }
    }

    const record: CorrelatedDownloadRecord = {
      downloadId: item.id,
      tabId: matched.tabId,
      ...(matched.guid !== undefined ? { guid: matched.guid } : {}),
      suggestedFilename: matched.suggestedFilename,
      correlatedAtMs: this.clock.monoNow(),
    };
    this.matchedByDownloadId.set(item.id, record);
    return record;
  }

  getCorrelatedDownload(downloadId: number): CorrelatedDownloadRecord | undefined {
    return this.matchedByDownloadId.get(downloadId);
  }

  consumeCorrelatedDownload(downloadId: number): CorrelatedDownloadRecord | undefined {
    const rec = this.matchedByDownloadId.get(downloadId);
    if (rec !== undefined) {
      this.matchedByDownloadId.delete(downloadId);
    }
    return rec;
  }

  clearTab(tabId: number): void {
    for (let i = this.pendingQueue.length - 1; i >= 0; i--) {
      if (this.pendingQueue[i]?.tabId === tabId) {
        this.pendingQueue.splice(i, 1);
      }
    }
    for (const [downloadId, rec] of this.matchedByDownloadId.entries()) {
      if (rec.tabId === tabId) {
        this.matchedByDownloadId.delete(downloadId);
      }
    }
  }

  clearAll(): void {
    this.pendingQueue.length = 0;
    this.matchedByDownloadId.clear();
  }

  pendingCount(): number {
    this.pruneExpired();
    return this.pendingQueue.length;
  }

  private pruneExpired(): void {
    const cutoff = this.clock.monoNow() - this.windowMs;
    while (this.pendingQueue.length > 0) {
      const head = this.pendingQueue[0];
      if (head !== undefined && head.recordedAtMs < cutoff) {
        this.pendingQueue.shift();
      } else {
        break;
      }
    }
  }
}

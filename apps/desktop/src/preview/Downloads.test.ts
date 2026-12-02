// Unit tests for Downloads.ts (GOAT 2 Wave 2 Lane W2-H: S2-12): filename sanitization, collision-safe
// save paths, idempotent session wiring, progress/done tracking, cancellation, bounded history, and dispose.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  createBrowserDownloadManager,
  resolveUniqueSavePath,
  sanitizeDownloadFilename,
  type DownloadItemLike,
  type DownloadSessionLike,
  type DownloadWebContentsLike,
} from "./Downloads.ts";
import type { DesktopPreviewDownloadRecord, DesktopPreviewDownloadState } from "./previewContracts.ts";

interface FakeDownloadItem extends DownloadItemLike {
  readonly setSavePathCalls: Array<string>;
  cancelCalls: number;
  emitUpdated(state: "progressing" | "interrupted", receivedBytes: number, totalBytes?: number): void;
  emitDone(state: "completed" | "cancelled" | "interrupted"): void;
}

const makeFakeDownloadItem = (input: {
  readonly url: string;
  readonly filename: string;
  readonly mimeType?: string;
  readonly totalBytes?: number;
  readonly initialSavePath?: string;
  readonly emitDoneOnCancel?: boolean;
}): FakeDownloadItem => {
  let savePath = input.initialSavePath ?? "";
  let totalBytes = input.totalBytes ?? 1_000;
  let receivedBytes = 0;
  let state: DesktopPreviewDownloadState = "progressing";
  const updatedListeners = new Set<(event: unknown, state: "progressing" | "interrupted") => void>();
  const doneListeners = new Set<(event: unknown, state: "completed" | "cancelled" | "interrupted") => void>();

  const item: FakeDownloadItem = {
    setSavePathCalls: [],
    cancelCalls: 0,
    getURL: () => input.url,
    getFilename: () => input.filename,
    getMimeType: () => input.mimeType ?? "application/octet-stream",
    getSavePath: () => savePath,
    setSavePath(nextPath) {
      savePath = nextPath;
      item.setSavePathCalls.push(nextPath);
    },
    getTotalBytes: () => totalBytes,
    getReceivedBytes: () => receivedBytes,
    getState: () => state,
    cancel() {
      item.cancelCalls += 1;
      state = "cancelled";
      if (input.emitDoneOnCancel !== false) {
        item.emitDone("cancelled");
      }
    },
    on(event, listener) {
      if (event === "updated") updatedListeners.add(listener);
    },
    off(event, listener) {
      if (event === "updated") {
        updatedListeners.delete(listener as (event: unknown, state: "progressing" | "interrupted") => void);
      }
      if (event === "done") {
        doneListeners.delete(listener as (event: unknown, state: "completed" | "cancelled" | "interrupted") => void);
      }
    },
    once(event, listener) {
      if (event === "done") doneListeners.add(listener);
    },
    emitUpdated(nextState, nextReceived, nextTotal) {
      state = nextState;
      receivedBytes = nextReceived;
      if (nextTotal !== undefined) totalBytes = nextTotal;
      for (const listener of [...updatedListeners]) {
        listener({}, nextState);
      }
    },
    emitDone(terminalState) {
      state = terminalState;
      for (const listener of [...doneListeners]) {
        doneListeners.delete(listener);
        listener({}, terminalState);
      }
    },
  };
  return item;
};

interface FakeDownloadSession extends DownloadSessionLike {
  readonly listenerCount: () => number;
  emitWillDownload(item: DownloadItemLike, webContents?: DownloadWebContentsLike): void;
}

const makeFakeDownloadSession = (): FakeDownloadSession => {
  const listeners = new Set<(event: unknown, item: DownloadItemLike, webContents: DownloadWebContentsLike) => void>();
  return {
    on(event, listener) {
      if (event === "will-download") listeners.add(listener);
    },
    off(event, listener) {
      if (event === "will-download") listeners.delete(listener);
    },
    listenerCount: () => listeners.size,
    emitWillDownload(item, webContents = { id: 101 }) {
      for (const listener of [...listeners]) {
        listener({}, item, webContents);
      }
    },
  };
};

describe("Downloads path helpers", () => {
  it("sanitizes filenames against traversal, separators, control chars, leading dots, and excessive length", () => {
    assert.equal(sanitizeDownloadFilename("report.pdf"), "report.pdf");
    assert.equal(sanitizeDownloadFilename("../../etc/passwd"), "passwd");
    assert.equal(sanitizeDownloadFilename("C:\\Users\\alice\\Downloads\\budget.xlsx"), "budget.xlsx");
    assert.equal(sanitizeDownloadFilename("nested/dir/archive.tar.gz/"), "archive.tar.gz");
    assert.equal(sanitizeDownloadFilename("bad\x00name\x1f\u202e.txt"), "badname.txt");
    assert.equal(sanitizeDownloadFilename("...hidden.txt"), "hidden.txt");
    assert.equal(sanitizeDownloadFilename(".."), "download");
    assert.equal(sanitizeDownloadFilename("."), "download");
    assert.equal(sanitizeDownloadFilename("   "), "download");
    assert.equal(sanitizeDownloadFilename(""), "download");
    assert.equal(sanitizeDownloadFilename("a<b>c:d|e?f*g.txt"), "a_b_c_d_e_f_g.txt");

    const veryLong = `${"x".repeat(250)}.pdf`;
    const capped = sanitizeDownloadFilename(veryLong);
    assert.equal(capped.length, 180);
    assert.ok(capped.endsWith(".pdf"));
  });

  it("resolves non-colliding save paths with numbered suffixes and UUID fallback", () => {
    const existing = new Set<string>(["/downloads/report.pdf", "/downloads/report (1).pdf"]);
    assert.equal(
      resolveUniqueSavePath("/downloads", "report.pdf", (p) => existing.has(p)),
      "/downloads/report (2).pdf",
    );

    const existingNoExt = new Set<string>(["/downloads/README"]);
    assert.equal(
      resolveUniqueSavePath("/downloads", "README", (p) => existingNoExt.has(p)),
      "/downloads/README (1)",
    );

    const alwaysExists = resolveUniqueSavePath("/downloads", "busy.zip", () => true);
    assert.match(alwaysExists, /^\/downloads\/busy-[0-9a-f]{8}\.zip$/);
  });
});

describe("createBrowserDownloadManager", () => {
  it("installs idempotently, reserves unique paths for concurrent downloads, and tracks lifecycle updates", () => {
    let clock = 1_000;
    const disk = new Set<string>();
    const createdDirs: Array<string> = [];
    const manager = createBrowserDownloadManager({
      getDownloadsDir: () => "/tmp/downloads",
      pathExists: (p) => disk.has(p),
      mkdir: (dir) => { createdDirs.push(dir); },
      now: () => {
        clock += 10;
        return clock;
      },
    });

    const session = makeFakeDownloadSession();
    manager.installOnSession(session);
    manager.installOnSession(session);
    assert.equal(session.listenerCount(), 1);

    const updates: Array<DesktopPreviewDownloadRecord> = [];
    const unsubscribe = manager.onUpdate((record) => updates.push(record));

    const item1 = makeFakeDownloadItem({
      url: "https://localhost:3000/report.pdf",
      filename: "../report.pdf",
      mimeType: "application/pdf",
      totalBytes: 2_000,
    });
    const item2 = makeFakeDownloadItem({
      url: "https://localhost:3000/report.pdf",
      filename: "report.pdf",
      mimeType: "application/pdf",
      totalBytes: 3_000,
    });

    session.emitWillDownload(item1, { id: 10 });
    session.emitWillDownload(item2, { id: 11 });

    assert.equal(item1.getSavePath(), "/tmp/downloads/report.pdf");
    assert.equal(item2.getSavePath(), "/tmp/downloads/report (1).pdf");
    assert.equal(createdDirs.length, 2);

    const [first, second] = manager.listDownloads();
    assert.ok(first !== undefined && second !== undefined);
    assert.equal(first.state, "progressing");
    assert.equal(first.webContentsId, 10);
    assert.equal(second.webContentsId, 11);

    item1.emitUpdated("progressing", 1_000, 2_000);
    assert.equal(manager.getDownload(first.id)?.receivedBytes, 1_000);

    item1.emitDone("completed");
    const completed = manager.getDownload(first.id);
    assert.equal(completed?.state, "completed");
    assert.ok(completed?.completedAt !== null);

    // Pre-set save paths are preserved verbatim without calling setSavePath.
    const preSet = makeFakeDownloadItem({
      url: "https://localhost:3000/preset.bin",
      filename: "preset.bin",
      initialSavePath: "/custom/preset.bin",
    });
    session.emitWillDownload(preSet, { id: 12 });
    assert.equal(preSet.setSavePathCalls.length, 0);
    assert.equal(preSet.getSavePath(), "/custom/preset.bin");

    unsubscribe();
    const countBeforeUnsub = updates.length;
    item2.emitDone("completed");
    assert.equal(updates.length, countBeforeUnsub);
  });

  it("cancels active progressing downloads and rejects unknown or completed downloads", () => {
    const manager = createBrowserDownloadManager({
      getDownloadsDir: () => "/tmp/downloads",
      pathExists: () => false,
      mkdir: () => undefined,
    });
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);

    const events: Array<DesktopPreviewDownloadRecord> = [];
    manager.onUpdate((record) => events.push(record));

    // Item whose cancel() synchronously triggers "done"
    const syncCancelItem = makeFakeDownloadItem({
      url: "https://localhost:3000/a.bin",
      filename: "a.bin",
      emitDoneOnCancel: true,
    });
    session.emitWillDownload(syncCancelItem);
    const id1 = manager.listDownloads()[0]!.id;
    assert.equal(manager.cancelDownload(id1), true);
    assert.equal(syncCancelItem.cancelCalls, 1);
    assert.equal(manager.getDownload(id1)?.state, "cancelled");
    assert.equal(manager.cancelDownload(id1), false);

    // Item whose cancel() does not synchronously emit "done"
    const asyncCancelItem = makeFakeDownloadItem({
      url: "https://localhost:3000/b.bin",
      filename: "b.bin",
      emitDoneOnCancel: false,
    });
    session.emitWillDownload(asyncCancelItem);
    const id2 = manager.listDownloads()[1]!.id;
    assert.equal(manager.cancelDownload(id2), true);
    assert.equal(manager.getDownload(id2)?.state, "cancelled");
    // Late async "done" does not double-emit.
    const eventsAfterCancel = events.filter((e) => e.id === id2 && e.state === "cancelled").length;
    asyncCancelItem.emitDone("cancelled");
    assert.equal(events.filter((e) => e.id === id2 && e.state === "cancelled").length, eventsAfterCancel);

    assert.equal(manager.cancelDownload("missing-id"), false);
  });

  it("retains bounded completed history while never evicting active progressing downloads", () => {
    const manager = createBrowserDownloadManager({
      getDownloadsDir: () => "/tmp/downloads",
      pathExists: () => false,
      mkdir: () => undefined,
      maxCompletedHistory: 3,
    });
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);

    // Start one long-running active download first.
    const activeItem = makeFakeDownloadItem({
      url: "https://localhost:3000/active.iso",
      filename: "active.iso",
    });
    session.emitWillDownload(activeItem);
    const activeId = manager.listDownloads()[0]!.id;

    // Complete 5 downloads; only the 3 newest completed ones + the 1 active one should remain.
    const completedIds: Array<string> = [];
    for (let i = 0; i < 5; i += 1) {
      const item = makeFakeDownloadItem({
        url: `https://localhost:3000/file-${i}.txt`,
        filename: `file-${i}.txt`,
      });
      session.emitWillDownload(item);
      const id = manager.listDownloads().at(-1)!.id;
      completedIds.push(id);
      item.emitDone("completed");
    }

    assert.ok(manager.getDownload(activeId) !== undefined);
    assert.equal(manager.getDownload(completedIds[0]!), undefined);
    assert.equal(manager.getDownload(completedIds[1]!), undefined);
    assert.ok(manager.getDownload(completedIds[2]!) !== undefined);
    assert.ok(manager.getDownload(completedIds[3]!) !== undefined);
    assert.ok(manager.getDownload(completedIds[4]!) !== undefined);
    assert.equal(manager.listDownloads().length, 4);

    manager.dispose();
    assert.equal(session.listenerCount(), 0);
  });
});

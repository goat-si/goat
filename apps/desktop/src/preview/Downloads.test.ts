// Unit tests for Downloads.ts (GOAT 2 Wave 2 Lane W2-H: S2-12): filename sanitization, collision-safe
// save paths, idempotent session wiring, progress/done tracking, cancellation, bounded history, and dispose.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  AGENT_DOWNLOADS_DIR_NAME,
  createBrowserDownloadManager,
  MAX_DOWNLOAD_URL_LENGTH,
  resolveAgentDownloadsDir,
  resolveUniqueSavePath,
  sanitizeDownloadFilename,
  sanitizeDownloadUrl,
  isBlockedAutoSaveExecutable,
  validateDataUriDownload,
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
    assert.ok(Buffer.byteLength(capped, "utf8") <= 200);
    assert.ok(capped.endsWith(".pdf"));

    // Windows reserved device names are prefixed so they never collide with OS devices.
    assert.equal(sanitizeDownloadFilename("CON"), "_CON");
    assert.equal(sanitizeDownloadFilename("nul.txt"), "_nul.txt");
    assert.equal(sanitizeDownloadFilename("COM1.log"), "_COM1.log");
    assert.equal(sanitizeDownloadFilename("lpt9.tar.gz"), "_lpt9.tar.gz");

    // Multi-byte UTF-8 (Korean/CJK) filenames are capped by UTF-8 bytes (well under 255-byte NAME_MAX).
    const koreanLong = `${"한".repeat(180)}.pdf`;
    const koreanCapped = sanitizeDownloadFilename(koreanLong);
    assert.ok(Buffer.byteLength(koreanCapped, "utf8") <= 200);
    assert.ok(koreanCapped.endsWith(".pdf"));
    assert.ok(!koreanCapped.includes("\uFFFD"));
  });

  it("sanitizes data/blob URLs to their scheme only and caps oversized http(s) URLs", () => {
    assert.equal(sanitizeDownloadUrl("data:application/pdf;base64," + "A".repeat(100_000)), "data:");
    assert.equal(sanitizeDownloadUrl("BLOB:https://example.com/1234-5678"), "blob:");
    const destination = "https://example.com/files/page.pdf";
    const input = new URL(destination);
    input.username = "fixture-user";
    input.password = "fixture-password";
    assert.ok(sanitizeDownloadUrl(input.href) === destination);
    const longUrl = `https://example.com/files/${"a".repeat(5_000)}`;
    const cappedUrl = sanitizeDownloadUrl(longUrl);
    assert.equal(cappedUrl.length, MAX_DOWNLOAD_URL_LENGTH);
    assert.ok(cappedUrl.endsWith("…"));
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
  it("defaults to Electron Save dialog mode without auto-writing to Downloads and tracks chosen path", () => {
    const manager = createBrowserDownloadManager();
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);

    const item = makeFakeDownloadItem({
      url: "https://example.com/manual.zip",
      filename: "manual.zip",
      totalBytes: 500,
    });
    session.emitWillDownload(item, { id: 7 });

    // Default policy MUST NOT call setSavePath automatically (preserves native Save dialog).
    assert.equal(item.setSavePathCalls.length, 0);
    assert.equal(manager.listDownloads()[0]?.savePath, "");

    // Once the user picks a path in Electron's Save dialog, updated/done captures it.
    item.setSavePath("/Users/test/Desktop/manual.zip");
    item.emitUpdated("progressing", 250, 500);
    assert.equal(manager.listDownloads()[0]?.savePath, "/Users/test/Desktop/manual.zip");
    item.emitDone("completed");
    assert.equal(manager.listDownloads()[0]?.state, "completed");
  });

  it("installs idempotently, reserves unique paths under explicit auto policy, and tracks lifecycle updates", () => {
    let clock = 1_000;
    const disk = new Set<string>();
    const createdDirs: Array<string> = [];
    const manager = createBrowserDownloadManager({
      resolveSaveTarget: () => ({ mode: "auto", dir: "/tmp/downloads" }),
      pathExists: (p) => disk.has(p),
      mkdir: (dir) => { createdDirs.push(dir); },
      now: () => {
        clock += 500;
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

  it("enforces per-tab concurrency caps, rate limits, policy cancellation, and throttles progress events", () => {
    let clock = 10_000;
    const manager = createBrowserDownloadManager({
      now: () => clock,
      maxConcurrentPerWebContents: 2,
      maxDownloadsPerWindow: 3,
      rateWindowMs: 60_000,
      progressThrottleMs: 250,
    });
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);

    const emitted: Array<DesktopPreviewDownloadRecord> = [];
    manager.onUpdate((r) => emitted.push(r));

    // 1 & 2 succeed (up to concurrency cap of 2); 3rd concurrent download on same tab is cancelled immediately.
    const d1 = makeFakeDownloadItem({ url: "data:text/plain;base64," + "Z".repeat(5_000), filename: "one.txt" });
    const d2 = makeFakeDownloadItem({ url: "https://example.com/two.txt", filename: "two.txt" });
    const d3 = makeFakeDownloadItem({ url: "https://example.com/three.txt", filename: "three.txt" });
    session.emitWillDownload(d1, { id: 55 });
    session.emitWillDownload(d2, { id: 55 });
    session.emitWillDownload(d3, { id: 55 });

    assert.equal(d3.cancelCalls, 1);
    assert.equal(manager.listDownloads().length, 2);
    assert.equal(manager.listDownloads()[0]?.url, "data:");

    // Rapid progress updates within 250ms throttle window are coalesced (record updates, emit throttled).
    const beforeUpdates = emitted.length;
    clock += 50;
    d1.emitUpdated("progressing", 100, 1_000);
    clock += 50;
    d1.emitUpdated("progressing", 200, 1_000);
    assert.equal(emitted.length, beforeUpdates);
    assert.equal(manager.listDownloads()[0]?.receivedBytes, 200);
    clock += 200; // total 300ms since start >= 250ms
    d1.emitUpdated("progressing", 400, 1_000);
    assert.equal(emitted.length, beforeUpdates + 1);

    // Complete both, start a 3rd (allowed within window=3), then 4th in same window is rate-limited.
    d1.emitDone("completed");
    d2.emitDone("completed");
    const d4 = makeFakeDownloadItem({ url: "https://example.com/four.txt", filename: "four.txt" });
    const d5 = makeFakeDownloadItem({ url: "https://example.com/five.txt", filename: "five.txt" });
    session.emitWillDownload(d4, { id: 55 });
    d4.emitDone("completed");
    session.emitWillDownload(d5, { id: 55 });
    assert.equal(d5.cancelCalls, 1);
    assert.equal(manager.listDownloads().length, 3);

    // Explicit policy cancel cancels before tracking.
    const cancelManager = createBrowserDownloadManager({
      resolveSaveTarget: () => ({ mode: "cancel", reason: "blocked-by-test" }),
    });
    const session2 = makeFakeDownloadSession();
    cancelManager.installOnSession(session2);
    const blocked = makeFakeDownloadItem({ url: "https://example.com/bad.exe", filename: "bad.exe" });
    session2.emitWillDownload(blocked, { id: 88 });
    assert.equal(blocked.cancelCalls, 1);
    assert.equal(cancelManager.listDownloads().length, 0);
  });

  it("BD-205: auto-saves agent/background tab downloads headlessly without OS Save dialog while keeping dialog mode for person tabs", () => {
    const existing = new Set<string>();
    const createdDirs: string[] = [];
    const manager = createBrowserDownloadManager({
      isAgentOrBackground: (wc) => wc.id === 700,
      getAgentDownloadsDir: () => "/tmp/goat2-agent-downloads",
      pathExists: (p) => existing.has(p),
      mkdir: (d) => createdDirs.push(d),
    });
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);

    // Agent/background tab (id 700) saves headlessly to a unique path without OS Save sheet deadlock.
    const agentItem = makeFakeDownloadItem({ url: "https://example.com/export.csv", filename: "export.csv" });
    session.emitWillDownload(agentItem, { id: 700 });
    assert.equal(agentItem.setSavePathCalls.length, 1);
    assert.equal(agentItem.setSavePathCalls[0], "/tmp/goat2-agent-downloads/export.csv");
    assert.deepEqual(createdDirs, ["/tmp/goat2-agent-downloads"]);

    // Interactive person tab (id 701) keeps Electron's native Save dialog (setSavePath NOT called).
    const personItem = makeFakeDownloadItem({ url: "https://example.com/manual.pdf", filename: "manual.pdf" });
    session.emitWillDownload(personItem, { id: 701 });
    assert.equal(personItem.setSavePathCalls.length, 0);
  });

  it("BD-205: restores native Save dialog when a person takes over an agent-opened tab", () => {
    let humanTookOver = false;
    const manager = createBrowserDownloadManager({
      isAgentOrBackground: (wc) => wc.id === 702 && !humanTookOver,
      getAgentDownloadsDir: () => "/tmp/goat2-agent-downloads",
      pathExists: () => false,
      mkdir: () => {},
    });
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);

    // While agent owns tab 702, download auto-saves headlessly.
    const whileAgent = makeFakeDownloadItem({ url: "https://example.com/a.csv", filename: "a.csv" });
    session.emitWillDownload(whileAgent, { id: 702 });
    assert.equal(whileAgent.setSavePathCalls.length, 1);

    // Once person takes over tab 702, native Save dialog is restored (setSavePath NOT called).
    humanTookOver = true;
    const whileHuman = makeFakeDownloadItem({ url: "https://example.com/b.csv", filename: "b.csv" });
    session.emitWillDownload(whileHuman, { id: 702 });
    assert.equal(whileHuman.setSavePathCalls.length, 0);
  });

  it("resolves deterministic traversal-safe per-thread agent download directories matching Rust upload_guard", () => {
    const dataDir = "/data/goat2";
    assert.equal(
      resolveAgentDownloadsDir(dataDir, "thr_abc123"),
      join(dataDir, AGENT_DOWNLOADS_DIR_NAME, "t-thr_abc123-36575414247d"),
    );
    assert.equal(
      resolveAgentDownloadsDir(dataDir, "repl-session:repl-42"),
      join(dataDir, AGENT_DOWNLOADS_DIR_NAME, "t-repl-session_rep-60d1cf6af9f9"),
    );
    assert.equal(
      resolveAgentDownloadsDir(dataDir, "../../etc/passwd"),
      join(dataDir, AGENT_DOWNLOADS_DIR_NAME, "t-etc_passwd-3754d6cb3a38"),
    );
    assert.equal(
      resolveAgentDownloadsDir(dataDir, null),
      join(dataDir, AGENT_DOWNLOADS_DIR_NAME, "unscoped"),
    );
    assert.equal(
      resolveAgentDownloadsDir(dataDir, "   "),
      join(dataDir, AGENT_DOWNLOADS_DIR_NAME, "unscoped"),
    );
  });

  it("isolates per-thread agent downloads, prevents overwrite, blocks symlink/base escapes, and enforces auto-save size cap", () => {
    const root = mkdtempSync(join(tmpdir(), "goat2-dl-test-"));
    try {
      const dataDir = join(root, "data");
      const outside = join(root, "outside");
      mkdirSync(dataDir, { recursive: true });
      mkdirSync(outside, { recursive: true });
      const baseDir = join(dataDir, AGENT_DOWNLOADS_DIR_NAME);
      const threadMap = new Map<number, string>([
        [801, "thr_alpha"],
        [802, "thr_beta"],
        [803, "thr_evil"],
      ]);

      // Plant a symlink at thr_evil's bucket pointing outside agentDownloadsBaseDir.
      mkdirSync(baseDir, { recursive: true });
      const evilBucket = resolveAgentDownloadsDir(dataDir, "thr_evil");
      symlinkSync(outside, evilBucket);

      const manager = createBrowserDownloadManager({
        isAgentOrBackground: (wc) => threadMap.has(wc.id),
        agentDownloadsBaseDir: baseDir,
        getAgentDownloadsDir: (wc) => resolveAgentDownloadsDir(dataDir, threadMap.get(wc.id) ?? null),
        maxAutoSaveBytes: 1_024,
      });
      const session = makeFakeDownloadSession();
      manager.installOnSession(session);

      // Thread A downloads two files with the same name -> isolated in thread A's bucket, no overwrite.
      const a1 = makeFakeDownloadItem({ url: "https://example.com/a.csv", filename: "../evil/report.csv", totalBytes: 512 });
      const a2 = makeFakeDownloadItem({ url: "https://example.com/a2.csv", filename: "report.csv", totalBytes: 512 });
      session.emitWillDownload(a1, { id: 801 });
      session.emitWillDownload(a2, { id: 801 });
      const alphaDirReal = realpathSync(resolveAgentDownloadsDir(dataDir, "thr_alpha"));
      assert.equal(a1.setSavePathCalls[0], join(alphaDirReal, "report.csv"));
      assert.equal(a2.setSavePathCalls[0], join(alphaDirReal, "report (1).csv"));

      // Thread B gets its own separate bucket directory.
      const b1 = makeFakeDownloadItem({ url: "https://example.com/b.csv", filename: "report.csv", totalBytes: 256 });
      session.emitWillDownload(b1, { id: 802 });
      const betaDirReal = realpathSync(resolveAgentDownloadsDir(dataDir, "thr_beta"));
      assert.equal(b1.setSavePathCalls[0], join(betaDirReal, "report.csv"));
      assert.notEqual(alphaDirReal, betaDirReal);

      // Symlinked bucket pointing outside baseDir -> cancelled fail-closed, setSavePath never called.
      const evilItem = makeFakeDownloadItem({ url: "https://example.com/e.csv", filename: "escape.csv", totalBytes: 128 });
      session.emitWillDownload(evilItem, { id: 803 });
      assert.equal(evilItem.cancelCalls, 1);
      assert.equal(evilItem.setSavePathCalls.length, 0);

      // Auto-save exceeding maxAutoSaveBytes at start -> cancelled fail-closed.
      const tooBig = makeFakeDownloadItem({ url: "https://example.com/huge.bin", filename: "huge.bin", totalBytes: 2_048 });
      session.emitWillDownload(tooBig, { id: 801 });
      assert.equal(tooBig.cancelCalls, 1);
      assert.equal(tooBig.setSavePathCalls.length, 0);

      // Auto-save exceeding maxAutoSaveBytes mid-stream -> cancelled during updated.
      const streamTooBig = makeFakeDownloadItem({ url: "https://example.com/stream.bin", filename: "stream.bin", totalBytes: 0 });
      session.emitWillDownload(streamTooBig, { id: 802 });
      assert.equal(streamTooBig.setSavePathCalls.length, 1);
      streamTooBig.emitUpdated("progressing", 2_048, 2_048);
      assert.equal(streamTooBig.cancelCalls, 1);

      // Auto-save jumping straight to done("completed") above cap without an updated tick -> removed & cancelled.
      const removedPaths: string[] = [];
      const doneCapManager = createBrowserDownloadManager({
        isAgentOrBackground: () => true,
        agentDownloadsBaseDir: baseDir,
        getAgentDownloadsDir: () => resolveAgentDownloadsDir(dataDir, "thr_done_cap"),
        maxAutoSaveBytes: 1_024,
        removeFile: (filePath) => removedPaths.push(filePath),
      });
      const doneCapSession = makeFakeDownloadSession();
      doneCapManager.installOnSession(doneCapSession);
      let doneReceived = 0;
      const doneTooBig = makeFakeDownloadItem({ url: "https://example.com/burst.bin", filename: "burst.bin", totalBytes: 0 });
      doneTooBig.getReceivedBytes = () => doneReceived;
      doneCapSession.emitWillDownload(doneTooBig, { id: 801 });
      assert.equal(doneTooBig.setSavePathCalls.length, 1);
      doneReceived = 4_096;
      doneTooBig.emitDone("completed");
      assert.equal(doneCapManager.listDownloads()[0]?.state, "cancelled");
      assert.equal(removedPaths.length, 1);

      // Strict child containment: targeting agentDownloadsBaseDir itself (not a thread child bucket) fails closed.
      const baseSelfManager = createBrowserDownloadManager({
        isAgentOrBackground: () => true,
        agentDownloadsBaseDir: baseDir,
        getAgentDownloadsDir: () => baseDir,
      });
      const baseSelfSession = makeFakeDownloadSession();
      baseSelfManager.installOnSession(baseSelfSession);
      const baseSelfItem = makeFakeDownloadItem({ url: "https://example.com/root.txt", filename: "root.txt", totalBytes: 10 });
      baseSelfSession.emitWillDownload(baseSelfItem, { id: 801 });
      assert.equal(baseSelfItem.cancelCalls, 1);
      assert.equal(baseSelfItem.setSavePathCalls.length, 0);

      // Person tab exceeding maxAutoSaveBytes keeps native Save dialog without auto-save cancellation.
      const personHuge = makeFakeDownloadItem({ url: "https://example.com/movie.mp4", filename: "movie.mp4", totalBytes: 50_000 });
      session.emitWillDownload(personHuge, { id: 999 });
      assert.equal(personHuge.cancelCalls, 0);
      assert.equal(personHuge.setSavePathCalls.length, 0);
      personHuge.emitUpdated("progressing", 50_000, 50_000);
      assert.equal(personHuge.cancelCalls, 0);

      // Failing mkdir cancels auto-save fail-closed instead of calling setSavePath.
      const failMkdirManager = createBrowserDownloadManager({
        isAgentOrBackground: () => true,
        getAgentDownloadsDir: () => "/tmp/goat2-broken-dir",
        mkdir: () => {
          throw new Error("EACCES");
        },
        pathExists: () => false,
      });
      const s2 = makeFakeDownloadSession();
      failMkdirManager.installOnSession(s2);
      const blocked = makeFakeDownloadItem({ url: "https://example.com/x.txt", filename: "x.txt", totalBytes: 10 });
      s2.emitWillDownload(blocked, { id: 801 });
      assert.equal(blocked.cancelCalls, 1);
      assert.equal(blocked.setSavePathCalls.length, 0);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

describe("data: URI downloads (Part 4-2 2.9d)", () => {
  const b64 = (text: string) => Buffer.from(text, "utf8").toString("base64");

  it("validates RFC 2397 headers, base64 shape, decoded size and dangerous types fail-closed", () => {
    const ok = validateDataUriDownload(`data:text/csv;charset=utf-8;base64,${b64("a,b\n1,2")}`, "export.csv", "text/csv", 1_000);
    assert.deepEqual(ok, { ok: true, mimeType: "text/csv", base64: true, decodedBytes: 7 });
    assert.deepEqual(validateDataUriDownload("data:,hello", "note.txt", "", 1_000), { ok: true, mimeType: "text/plain", base64: false, decodedBytes: 5 });
    assert.equal(validateDataUriDownload("data:application/octet-stream;base64,AAAA", "blob.bin", "application/octet-stream", 1_000).ok, true);

    const reason = (url: string, filename = "file.txt", mime = "", max = 1_000) => {
      const verdict = validateDataUriDownload(url, filename, mime, max);
      return verdict.ok ? "ok" : verdict.reason;
    };
    assert.equal(reason("data:text/plain;base64" + "x".repeat(600)), "malformed_data_uri", "no comma within the header bound");
    assert.equal(reason("data:text/pl\u0000ain,abc"), "malformed_data_uri");
    assert.equal(reason("data:text plain,abc"), "malformed_data_uri");
    assert.equal(reason("data:;base64,QUJDRA="), "malformed_data_uri", "base64 length not a multiple of 4");
    assert.equal(reason("data:;base64,QU*D"), "malformed_data_uri");
    assert.equal(reason("data:;base64,===="), "malformed_data_uri");
    assert.equal(reason(`data:;base64,${"A".repeat(4_000)}`, "big.txt", "", 2_999), "data_uri_too_large");
    assert.equal(reason("data:text/plain,abcd", "x.txt", "", 3), "data_uri_too_large");
    for (const mime of ["text/html", "TEXT/HTML;charset=utf-8", "image/svg+xml", "application/javascript", "text/ecmascript", "application/x-msdownload"]) {
      assert.equal(reason(`data:${mime},x`), "dangerous_data_uri", mime);
      assert.equal(reason("data:application/octet-stream,x", "file.txt", mime), "dangerous_data_uri", "reported " + mime);
    }
    for (const filename of ["Payload.EXE", "page.HTML", "run.sh.", "drawing.Svg", "evil.js  ", "dir/../inst.MsI"]) {
      assert.equal(reason("data:application/octet-stream,x", filename, "application/octet-stream"), "dangerous_data_uri", filename);
    }
    assert.equal(reason("data:application/octet-stream,x", "stream.bin", "application/octet-stream"), "ok", ".bin is data");
  });

  it("cancels a dangerous, malformed or oversized data: download, even with a preset save path, and keeps safe ones", () => {
    const manager = createBrowserDownloadManager({ maxDataUriBytes: 64 });
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);
    const html = makeFakeDownloadItem({ url: "data:text/html,<script>1</script>", filename: "download", totalBytes: 0, initialSavePath: "/tmp/x" });
    session.emitWillDownload(html);
    assert.equal(html.cancelCalls, 1);
    const big = makeFakeDownloadItem({ url: `data:;base64,${"A".repeat(100)}`, filename: "big.txt", totalBytes: 0 });
    session.emitWillDownload(big);
    assert.equal(big.cancelCalls, 1);
    const exe = makeFakeDownloadItem({ url: "data:application/octet-stream;base64,TVo=", filename: "Payload.EXE" });
    session.emitWillDownload(exe);
    assert.equal(exe.cancelCalls, 1);
    assert.equal(manager.listDownloads().length, 0);

    const csv = makeFakeDownloadItem({ url: `data:text/csv;base64,${b64("a,b")}`, filename: "report.csv", mimeType: "text/csv" });
    session.emitWillDownload(csv);
    assert.equal(csv.cancelCalls, 0);
    assert.equal(manager.listDownloads()[0]?.url, "data:");
  });

  it("checks a data: payload's decoded size and program extensions against agent auto-save", () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-data-uri-"));
    try {
      const manager = createBrowserDownloadManager({
        resolveSaveTarget: () => ({ mode: "auto", dir }),
        maxAutoSaveBytes: 10,
        pathExists: () => false,
        mkdir: () => undefined,
      });
      const session = makeFakeDownloadSession();
      manager.installOnSession(session);
      const tooBig = makeFakeDownloadItem({ url: `data:text/plain;base64,${b64("0123456789ABCDEF")}`, filename: "notes.txt", totalBytes: 0 });
      session.emitWillDownload(tooBig);
      assert.equal(tooBig.cancelCalls, 1, "totalBytes 0 never hides the decoded size");
      const program = makeFakeDownloadItem({ url: "https://example.com/tool", filename: "Setup.Exe", totalBytes: 5 });
      session.emitWillDownload(program);
      assert.equal(program.cancelCalls, 1);
      assert.equal(isBlockedAutoSaveExecutable("burst.bin"), false);
      const small = makeFakeDownloadItem({ url: "data:,hi", filename: "hi.txt", totalBytes: 0 });
      session.emitWillDownload(small);
      assert.equal(small.cancelCalls, 0);
      assert.equal(small.setSavePathCalls.length, 1);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("auto-save program guard and data: byte counting (C-Gate #1)", () => {
  it("refuses programs on every agent auto-save, a preset save path included, and never .bin", () => {
    for (const name of ["tool.JS", "run.mjs", "x.cjs", "a.bash", "a.zsh", "go.command", "t.tool", "l.lnk", "h.hta", "s.ps1", "v.vbs", "s.scr", "j.jar", "a.apk", "r.reg", "c.cpl", "p.pif", "x.com", "app.desktop", "App.AppImage", "Setup.EXE"]) {
      assert.equal(isBlockedAutoSaveExecutable(name), true, name);
    }
    for (const name of ["burst.bin", "stream.bin", "report.csv", "page.html"]) assert.equal(isBlockedAutoSaveExecutable(name), false, name);

    const manager = createBrowserDownloadManager({ isAgentOrBackground: (wc) => wc.id === 700 });
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);
    const agentPreset = makeFakeDownloadItem({ url: "https://example.com/t", filename: "tool.js", initialSavePath: "/tmp/agent/tool.js" });
    session.emitWillDownload(agentPreset, { id: 700 });
    assert.equal(agentPreset.cancelCalls, 1);
    const renamed = makeFakeDownloadItem({ url: "https://example.com/t", filename: "notes.txt", initialSavePath: "/tmp/agent/notes.AppImage" });
    session.emitWillDownload(renamed, { id: 700 });
    assert.equal(renamed.cancelCalls, 1, "the preset path's own name is checked too");
    const agentBin = makeFakeDownloadItem({ url: "https://example.com/b", filename: "preset.bin", initialSavePath: "/tmp/agent/preset.bin" });
    session.emitWillDownload(agentBin, { id: 700 });
    assert.equal(agentBin.cancelCalls, 0);
    const personPreset = makeFakeDownloadItem({ url: "https://example.com/t", filename: "tool.js", initialSavePath: "/home/me/tool.js" });
    session.emitWillDownload(personPreset, { id: 701 });
    assert.equal(personPreset.cancelCalls, 0, "a person's own download keeps its choice");
  });

  it("counts a plain data: payload in percent-decoded UTF-8 bytes, not string length", () => {
    const size = (url: string, max: number) => {
      const verdict = validateDataUriDownload(url, "a.txt", "", max);
      return verdict.ok ? verdict.decodedBytes : verdict.reason;
    };
    assert.equal(size("data:,%E2%82%AC", 10), 3);
    assert.equal(size("data:,\u20AC\u20AC", 10), 6);
    assert.equal(size("data:,\u20AC\u20AC", 5), "data_uri_too_large");
    assert.equal(size("data:,\u{1F600}a", 10), 5);
    assert.equal(size("data:,%zz%4", 10), 5, "a % without two hex digits is a plain character");
  });

  it("keeps a bounded record of downloads refused before they started, apart from the history", () => {
    const manager = createBrowserDownloadManager({
      now: () => 5_000,
      maxDownloadsPerWindow: 1,
      isAgentOrBackground: (wc) => wc.id === 1,
      getAgentDownloadsDir: () => "/tmp/goat2-agent-downloads",
      pathExists: () => false,
      mkdir: () => undefined,
    });
    const session = makeFakeDownloadSession();
    manager.installOnSession(session);
    const program = makeFakeDownloadItem({ url: "https://example.com/setup.exe", filename: "setup.exe" });
    session.emitWillDownload(program, { id: 1 });
    assert.equal(program.cancelCalls, 1);
    session.emitWillDownload(makeFakeDownloadItem({ url: "blob:https://example.com/4b1c", filename: "two.csv" }), { id: 1 });
    assert.deepEqual(
      manager.listRefusedDownloads().map((r) => [r.filename, r.url, r.state, r.refusedReason, r.savePath, r.startedAt, r.webContentsId]),
      [
        ["setup.exe", "https://example.com/setup.exe", "cancelled", "program_blocked", "", 5_000, 1],
        ["two.csv", "blob:", "cancelled", "download_limit", "", 5_000, 1],
      ],
    );
    assert.deepEqual(manager.listDownloads(), [], "the person's history shows nothing that never started");
    for (let i = 0; i < 100; i += 1) session.emitWillDownload(makeFakeDownloadItem({ url: "https://example.com/x", filename: i + ".csv" }), { id: 1 });
    assert.equal(manager.listRefusedDownloads().length, 64);
    assert.equal(manager.listRefusedDownloads().at(-1)?.filename, "99.csv");
    manager.dispose();
    assert.deepEqual(manager.listRefusedDownloads(), []);
  });
});

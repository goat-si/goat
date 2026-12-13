import { describe, expect, it, vi } from "vitest";
import {
  DEFAULT_DOWNLOAD_GUARD_MS,
  DownloadGuardManager,
  buildIsolatedDownloadPath,
  classifyDataUriDownload,
  isBlockedExecutableFilename,
  sanitizeDownloadFilename,
  type DownloadChangedListener,
  type DownloadsChromeApi,
  type FilenameListener,
} from "../downloads.ts";
import type { DownloadEventFrame } from "../protocol.ts";
import { FakeClock } from "./testHelpers.ts";

function createDownloadsHarness(hasPermission: boolean = true) {
  const clock = new FakeClock();
  const filenameListeners = new Set<FilenameListener>();
  const changedListeners = new Set<DownloadChangedListener>();
  const events: DownloadEventFrame[] = [];
  const cancelSpy = vi.fn(async (_id: number) => {});
  const notifySpy = vi.fn((_title: string, _msg: string) => {});
  const addFilenameSpy = vi.fn((fn: FilenameListener) => {
    filenameListeners.add(fn);
  });
  const removeFilenameSpy = vi.fn((fn: FilenameListener) => {
    filenameListeners.delete(fn);
  });

  const api: DownloadsChromeApi = {
    hasDownloadsPermission: async () => hasPermission,
    hasNotificationsPermission: async () => true,
    cancelDownload: cancelSpy,
    addDeterminingFilenameListener: addFilenameSpy,
    removeDeterminingFilenameListener: removeFilenameSpy,
    addChangedListener: (fn) => changedListeners.add(fn),
    removeChangedListener: (fn) => changedListeners.delete(fn),
    notifyBlocked: notifySpy,
  };

  const mgr = new DownloadGuardManager(api, (ev) => events.push(ev), clock);
  return {
    clock,
    mgr,
    events,
    filenameListeners,
    changedListeners,
    cancelSpy,
    notifySpy,
    addFilenameSpy,
    removeFilenameSpy,
  };
}

describe("downloads: dynamic 30s guard, startup orphan cleanup, executable blocklist, and path isolation", () => {
  it("registers and immediately removes a no-op listener on SW startup to clear orphan listeners", async () => {
    const h = createDownloadsHarness(true);
    const cleaned = await h.mgr.cleanupOrphanListenerOnBoot();
    expect(cleaned).toBe(true);
    expect(h.addFilenameSpy).toHaveBeenCalledTimes(1);
    expect(h.removeFilenameSpy).toHaveBeenCalledTimes(1);
    expect(h.filenameListeners.size).toBe(0);
    expect(h.mgr.isListenerAttached()).toBe(false);
  });

  it("refuses armDownloadGuard when optional downloads permission is not granted", async () => {
    const h = createDownloadsHarness(false);
    await expect(h.mgr.armDownloadGuard(10, "sess-1")).rejects.toMatchObject({
      code: "downloads_permission_required",
      nothingSent: true,
    });
    expect(h.mgr.isListenerAttached()).toBe(false);
  });

  it("arms dynamic 30s listener, isolates safe filenames, and disarms automatically after 30s", async () => {
    const h = createDownloadsHarness(true);
    expect(h.mgr.isListenerAttached()).toBe(false);

    await h.mgr.armDownloadGuard(10, "Session #42 / Report", DEFAULT_DOWNLOAD_GUARD_MS);
    expect(h.mgr.isListenerAttached()).toBe(true);
    expect(h.filenameListeners.size).toBe(1);

    const listener = [...h.filenameListeners][0];
    const suggest = vi.fn();
    listener?.(
      {
        id: 101,
        url: "https://example.com/report.pdf",
        filename: "../../evil/report.pdf",
        mime: "application/pdf",
        totalBytes: 4096,
      },
      suggest,
    );

    expect(suggest).toHaveBeenCalledWith({
      filename: "goat-downloads/Session-42-Report/report.pdf",
      conflictAction: "uniquify",
    });
    expect(h.cancelSpy).not.toHaveBeenCalled();
    expect(h.events).toEqual([
      {
        v: 1,
        t: "download.event",
        tabId: 10,
        downloadId: "101",
        filename: "goat-downloads/Session-42-Report/report.pdf",
        state: "in_progress",
        mime: "application/pdf",
        totalBytes: 4096,
      },
    ]);

    // Complete notification via onChanged
    const changed = [...h.changedListeners][0];
    changed?.({ id: 101, state: { current: "complete" } });
    expect(h.events[1]?.state).toBe("complete");

    // P1-8: Guard window expires while a second download is still in flight ->
    // onDeterminingFilename detaches at 30s, but onChanged stays attached until download completes!
    listener?.(
      {
        id: 102,
        url: "https://example.com/large.zip",
        filename: "large.zip",
        mime: "application/zip",
        totalBytes: 50_000_000,
      },
      vi.fn(),
    );
    h.clock.advance(DEFAULT_DOWNLOAD_GUARD_MS + 10);
    expect(h.mgr.isListenerAttached()).toBe(false);
    expect(h.filenameListeners.size).toBe(0);
    expect(h.mgr.isChangedListenerAttached()).toBe(true);
    expect(h.changedListeners.size).toBe(1);

    // Completing the slow download emits complete and THEN detaches onChanged
    changed?.({ id: 102, state: { current: "complete" } });
    expect(h.events[h.events.length - 1]).toMatchObject({
      downloadId: "102",
      state: "complete",
    });
    expect(h.mgr.isChangedListenerAttached()).toBe(false);
    expect(h.changedListeners.size).toBe(0);
  });

  it("fail-closed blocks all executable extensions, returns async true from listener, and waits for cancelDownload before suggest()", async () => {
    const executables = [
      "setup.exe",
      "installer.MSI",
      "archive.dmg",
      "pkg.pkg",
      "bundle.app",
      "run.sh",
      "script.bat",
      "cmd.cmd",
      "hack.ps1",
      "macro.vbs",
      "screen.scr",
      "payload.jar",
      "app.apk",
      "sneaky.exe. ",
    ];
    for (const file of executables) {
      expect(isBlockedExecutableFilename(file), `expected blocked: ${file}`).toBe(true);
    }
    expect(isBlockedExecutableFilename("report.pdf")).toBe(false);
    expect(isBlockedExecutableFilename("archive.tar.gz")).toBe(false);
    expect(sanitizeDownloadFilename("..\\..\\Users\\x\\file?.txt")).toBe("file_.txt");
    expect(buildIsolatedDownloadPath("my_session", "data.csv")).toBe(
      "goat-downloads/my_session/data.csv",
    );

    const h = createDownloadsHarness(true);
    let releaseCancel: () => void = () => {};
    h.cancelSpy.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          releaseCancel = resolve;
        }),
    );
    await h.mgr.armDownloadGuard(10, "s1", 30_000);
    const listener = [...h.filenameListeners][0];
    const suggest = vi.fn();
    const isAsync = listener?.(
      {
        id: 202,
        url: "https://example.com/malware.dmg",
        filename: "malware.dmg",
        mime: "application/x-apple-diskimage",
        totalBytes: 9999,
      },
      suggest,
    );

    // P1-8: Returns true for async suggest and does NOT call suggest() until cancelDownload settles
    expect(isAsync).toBe(true);
    expect(h.cancelSpy).toHaveBeenCalledWith(202);
    expect(suggest).not.toHaveBeenCalled();

    releaseCancel();
    await Promise.resolve();
    await Promise.resolve();
    expect(suggest).toHaveBeenCalledTimes(1);
    expect(h.events).toHaveLength(1);
    expect(h.events[0]).toMatchObject({
      t: "download.event",
      tabId: 10,
      downloadId: "202",
      filename: "malware.dmg",
      state: "blocked_executable",
    });
  });
});

describe("downloads: data: URI guard (Part 4-2 2.9d)", () => {
  it("classifies data: downloads fail-closed with casefolded extensions and exact base64 shape", () => {
    expect(classifyDataUriDownload("data:text/csv;base64,YSxi", "report.csv", "text/csv")).toBe("ok");
    expect(classifyDataUriDownload("data:,hello", "note.txt", undefined)).toBe("ok");
    expect(classifyDataUriDownload("data:application/octet-stream,x", "stream.bin", "application/octet-stream")).toBe("ok");
    for (const name of ["Payload.EXE", "page.HTML", "icon.Svg", "evil.js. ", "doc.MHT"]) {
      expect(classifyDataUriDownload("data:application/octet-stream,x", name, "application/octet-stream"), name).toBe("blocked_executable");
    }
    expect(classifyDataUriDownload("data:TEXT/HTML;charset=utf-8,<b>", "download", undefined)).toBe("blocked_executable");
    expect(classifyDataUriDownload("data:,x", "file.txt", "application/javascript")).toBe("blocked_executable");
    expect(classifyDataUriDownload("data:;base64,QUJDRA=", "a.txt", undefined)).toBe("interrupted");
    expect(classifyDataUriDownload("data:;base64,QU*D", "a.txt", undefined)).toBe("interrupted");
    expect(classifyDataUriDownload("data:text/plain" + "x".repeat(600), "a.txt", undefined)).toBe("interrupted");
    expect(classifyDataUriDownload("data:text/pl\u0001ain,x", "a.txt", undefined)).toBe("interrupted");
    expect(classifyDataUriDownload(`data:;base64,${"A".repeat(8)}`, "a.txt", undefined, 5)).toBe("interrupted");
  });

  it("cancels a dangerous or malformed data: download in the guard before suggest() and reports its state", async () => {
    const h = createDownloadsHarness(true);
    await h.mgr.armDownloadGuard(10, "s1", 30_000);
    const listener = [...h.filenameListeners][0];
    const htmlSuggest = vi.fn();
    expect(listener?.({ id: 301, url: "data:text/html,<script>1</script>", filename: "Page.HTML", mime: "text/html", totalBytes: 0 }, htmlSuggest)).toBe(true);
    const badSuggest = vi.fn();
    expect(listener?.({ id: 302, url: "data:;base64,QUJ", filename: "a.txt", totalBytes: 0 }, badSuggest)).toBe(true);
    const okSuggest = vi.fn();
    expect(listener?.({ id: 303, url: "data:text/plain,hi", filename: "hi.txt", totalBytes: 0 }, okSuggest)).toBeUndefined();
    await Promise.resolve();
    await Promise.resolve();
    expect(h.cancelSpy.mock.calls.map(([id]) => id)).toEqual([301, 302]);
    expect(htmlSuggest).toHaveBeenCalledWith();
    expect(badSuggest).toHaveBeenCalledWith();
    expect(okSuggest).toHaveBeenCalledWith({ filename: "goat-downloads/s1/hi.txt", conflictAction: "uniquify" });
    expect(h.events.map((e) => [e.downloadId, e.state])).toEqual([
      ["301", "blocked_executable"],
      ["302", "interrupted"],
      ["303", "in_progress"],
    ]);
  });
});

describe("downloads: data: size and cancel failure (C-Gate #1)", () => {
  it("counts a plain data: payload in percent-decoded UTF-8 bytes, not string length", () => {
    expect(classifyDataUriDownload("data:,%E2%82%AC", "a.txt", undefined, 3)).toBe("ok");
    expect(classifyDataUriDownload("data:,%E2%82%AC%", "a.txt", undefined, 3)).toBe("interrupted");
    expect(classifyDataUriDownload("data:,\u20AC\u20AC", "a.txt", undefined, 5)).toBe("interrupted");
    expect(classifyDataUriDownload("data:,\u20AC\u20AC", "a.txt", undefined, 6)).toBe("ok");
    expect(classifyDataUriDownload("data:,\u{1F600}", "a.txt", undefined, 3)).toBe("interrupted");
    expect(classifyDataUriDownload("data:,%zz", "a.txt", undefined, 3)).toBe("ok");
  });

  it("never hands Chrome the original name back when every cancel fails", async () => {
    const flush = async () => {
      for (let i = 0; i < 20; i += 1) await Promise.resolve();
    };
    const h = createDownloadsHarness(true);
    h.cancelSpy.mockImplementation(async () => {
      throw new Error("Download must be in progress");
    });
    await h.mgr.armDownloadGuard(10, "s1", 30_000);
    const listener = [...h.filenameListeners][0];
    const suggest = vi.fn();
    expect(listener?.({ id: 401, url: "https://example.com/x", filename: "Setup.EXE", totalBytes: 10 }, suggest)).toBe(true);
    await flush();
    expect(suggest).toHaveBeenCalledTimes(1);
    expect(suggest).toHaveBeenCalledWith({ filename: "goat-downloads/s1/blocked-download-401.blocked", conflictAction: "uniquify" });
    expect(h.cancelSpy).toHaveBeenCalledTimes(4);

    // A cancel that works on a retry settles the name with no suggestion, as before.
    h.cancelSpy.mockReset();
    h.cancelSpy.mockRejectedValueOnce(new Error("busy")).mockResolvedValue(undefined);
    const retried = vi.fn();
    listener?.({ id: 402, url: "data:text/html,x", filename: "page.html", totalBytes: 1 }, retried);
    await flush();
    expect(retried).toHaveBeenCalledWith();
    expect(h.cancelSpy).toHaveBeenCalledTimes(2);
  });
});

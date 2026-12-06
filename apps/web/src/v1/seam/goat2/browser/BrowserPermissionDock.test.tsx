// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toastManager } from "../../../components/ui/toast";
import type {
  Goat2PreviewDownloadRecord,
  Goat2PreviewDownloadsBridge,
  Goat2PreviewPermissionRequest,
  Goat2PreviewPermissionSettledEvent,
  Goat2PreviewPermissionsBridge,
} from "../../../components/preview/previewBridge";
import {
  BrowserPermissionDock,
  resetBrowserPermissionsStoreForTests,
} from "./BrowserPermissionDock.tsx";
import {
  BrowserDownloadPill,
  BrowserDownloadsTracker,
  resetBrowserDownloadsStoreForTests,
} from "./BrowserDownloadPill.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  resetBrowserPermissionsStoreForTests();
  resetBrowserDownloadsStoreForTests();
  vi.restoreAllMocks();
});

describe("BrowserPermissionDock (B-P0-1)", () => {
  it("subscribes on mount, displays queued permission requests, responds cleanly, and unsubscribes on unmount", async () => {
    let onRequestListener: ((req: Goat2PreviewPermissionRequest) => void) | null = null;
    let onSettledListener: ((ev: Goat2PreviewPermissionSettledEvent) => void) | null = null;
    const offRequest = vi.fn();
    const offSettled = vi.fn();
    const respond = vi.fn().mockResolvedValue(true);

    const mediaRequest: Goat2PreviewPermissionRequest = {
      requestId: "perm-1",
      kind: "media",
      origin: "https://meet.example.test",
      message: "Allow access to camera and microphone?",
      mediaDevices: ["camera", "microphone"],
      choices: ["allow-once", "allow-origin", "block"],
      webContentsId: 42,
      createdAt: 1000,
    };
    const geoRequest: Goat2PreviewPermissionRequest = {
      requestId: "perm-2",
      kind: "geolocation",
      origin: "https://maps.example.test",
      message: "Allow access to your location?",
      choices: ["allow-once", "block"],
      webContentsId: 42,
      createdAt: 1001,
    };

    const bridge: Goat2PreviewPermissionsBridge = {
      respond,
      listPending: vi.fn().mockResolvedValue([mediaRequest]),
      onRequest: vi.fn((listener) => {
        onRequestListener = listener;
        return offRequest;
      }),
      onSettled: vi.fn((listener) => {
        onSettledListener = listener;
        return offSettled;
      }),
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    await act(async () => {
      root.render(<BrowserPermissionDock bridge={bridge} />);
    });

    // Hydrates pending request via listPending and renders quiet non-modal dock.
    await vi.waitFor(() => {
      const dock = container.querySelector<HTMLElement>("[data-browser-permission-dock]");
      expect(dock).not.toBeNull();
      expect(dock?.textContent).toContain("Camera & Microphone");
      expect(dock?.textContent).toContain("https://meet.example.test");
    });

    // Queueing a second request via onRequest updates the queue counter.
    await act(async () => {
      onRequestListener?.(geoRequest);
    });
    expect(container.querySelector("[data-permission-queue-count]")?.textContent).toBe("1 / 2");

    // Clicking Allow once responds with "allow-once" and advances to the queued geolocation request.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-permission-decision="allow-once"]')?.click();
      await Promise.resolve();
    });
    expect(respond).toHaveBeenCalledWith("perm-1", "allow-once");
    await vi.waitFor(() => {
      const dock = container.querySelector<HTMLElement>("[data-browser-permission-dock]");
      expect(dock?.getAttribute("data-permission-kind")).toBe("geolocation");
      expect(dock?.textContent).toContain("https://maps.example.test");
    });

    // Settling the remaining request removes the dock cleanly (0px footprint).
    await act(async () => {
      onSettledListener?.({ requestId: "perm-2", reason: "timeout" });
    });
    expect(container.querySelector("[data-browser-permission-dock]")).toBeNull();

    // Unmounting detaches both IPC listeners (sending dock inactive to Electron main).
    cleanup();
    cleanup = null;
    expect(offRequest).toHaveBeenCalledTimes(1);
    expect(offSettled).toHaveBeenCalledTimes(1);
  });

  it("surfaces toast errors when respond rejects", async () => {
    const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "t-1");
    const req: Goat2PreviewPermissionRequest = {
      requestId: "perm-err",
      kind: "openExternal",
      origin: "https://app.example.test",
      message: "Open external application?",
      externalUrl: "slack://open",
      choices: ["allow-once", "block"],
      webContentsId: 7,
      createdAt: 2000,
    };
    const bridge: Goat2PreviewPermissionsBridge = {
      respond: vi.fn().mockRejectedValue(new Error("Permission channel closed")),
      listPending: vi.fn().mockResolvedValue([req]),
      onRequest: vi.fn(() => () => undefined),
      onSettled: vi.fn(() => () => undefined),
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    await act(async () => {
      root.render(<BrowserPermissionDock bridge={bridge} />);
    });
    await vi.waitFor(() => {
      expect(container.querySelector("[data-browser-permission-dock]")).not.toBeNull();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-permission-decision="block"]')?.click();
      await Promise.resolve();
    });
    await vi.waitFor(() => {
      expect(toastSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          type: "error",
          description: "Permission channel closed",
        }),
      );
    });
  });
});

describe("BrowserDownloadPill (B-P1-1)", () => {
  it("stays hidden when idle, displays active download progress with cancel, and reveals completed files", async () => {
    let onUpdateListener: ((record: Goat2PreviewDownloadRecord) => void) | null = null;
    const cancel = vi.fn().mockResolvedValue(true);
    const revealArtifact = vi.fn().mockResolvedValue(undefined);
    const bridge: Goat2PreviewDownloadsBridge = {
      list: vi.fn().mockResolvedValue([]),
      cancel,
      onUpdate: vi.fn((listener) => {
        onUpdateListener = listener;
        return () => undefined;
      }),
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    await act(async () => {
      root.render(<BrowserDownloadPill bridge={bridge} onRevealArtifact={revealArtifact} />);
    });
    expect(container.querySelector("[data-browser-downloads-pill]")).toBeNull();

    // Active download arrives via onUpdate -> renders compact progress pill (50%).
    const activeRecord: Goat2PreviewDownloadRecord = {
      id: "dl-1",
      url: "https://files.example.test/report.pdf",
      filename: "report.pdf",
      mimeType: "application/pdf",
      savePath: "/tmp/report.pdf",
      totalBytes: 1000,
      receivedBytes: 500,
      state: "progressing",
      startedAt: 1000,
      completedAt: null,
      webContentsId: 11,
    };
    await act(async () => {
      onUpdateListener?.(activeRecord);
    });
    const pill = container.querySelector<HTMLButtonElement>("[data-browser-downloads-pill]");
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toContain("50%");

    // Open popover and cancel active download.
    await act(async () => {
      pill?.click();
    });
    const cancelBtn = document.body.querySelector<HTMLButtonElement>('[data-download-cancel="dl-1"]');
    expect(cancelBtn).not.toBeNull();
    await act(async () => {
      cancelBtn?.click();
      await Promise.resolve();
    });
    expect(cancel).toHaveBeenCalledWith("dl-1");

    // Completed download reveals file in folder and can be dismissed locally.
    await act(async () => {
      onUpdateListener?.({
        ...activeRecord,
        receivedBytes: 1000,
        state: "completed",
        completedAt: 2000,
      });
    });
    const revealBtn = document.body.querySelector<HTMLButtonElement>('[data-download-reveal="dl-1"]');
    expect(revealBtn).not.toBeNull();
    await act(async () => {
      revealBtn?.click();
      await Promise.resolve();
    });
    expect(revealArtifact).toHaveBeenCalledWith("/tmp/report.pdf");

    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-download-dismiss="dl-1"]')?.click();
    });
    expect(container.querySelector("[data-browser-downloads-pill]")).toBeNull();
  });

  it("keeps downloads.onUpdate subscribed via BrowserDownloadsTracker when BrowserDownloadPill unmounts (R3-A-P2-1)", async () => {
    let onUpdateListener: ((record: Goat2PreviewDownloadRecord) => void) | null = null;
    const offUpdate = vi.fn();
    const list = vi.fn().mockResolvedValue([]);
    const bridge: Goat2PreviewDownloadsBridge = {
      list,
      cancel: vi.fn().mockResolvedValue(true),
      onUpdate: vi.fn((listener) => {
        onUpdateListener = listener;
        return offUpdate;
      }),
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    // Mount root tracker + tab pill together.
    await act(async () => {
      root.render(
        <>
          <BrowserDownloadsTracker bridge={bridge} />
          <BrowserDownloadPill bridge={bridge} />
        </>,
      );
    });
    expect(list).toHaveBeenCalledTimes(1);

    // Unmount BrowserDownloadPill (user closed/switched away from right-panel Browser tab).
    await act(async () => {
      root.render(<BrowserDownloadsTracker bridge={bridge} />);
    });
    expect(offUpdate).not.toHaveBeenCalled();

    // Background download progresses and completes while no Browser tab is mounted.
    const completedRecord: Goat2PreviewDownloadRecord = {
      id: "dl-bg",
      url: "https://files.example.test/archive.zip",
      filename: "archive.zip",
      mimeType: "application/zip",
      savePath: "/tmp/archive.zip",
      totalBytes: 2048,
      receivedBytes: 2048,
      state: "completed",
      startedAt: 3000,
      completedAt: 3500,
      webContentsId: 19,
    };
    await act(async () => {
      onUpdateListener?.({ ...completedRecord, state: "progressing", receivedBytes: 1024, completedAt: null });
      onUpdateListener?.(completedRecord);
    });

    // Reopening BrowserDownloadPill immediately displays the completed download with zero extra list() call.
    await act(async () => {
      root.render(
        <>
          <BrowserDownloadsTracker bridge={bridge} />
          <BrowserDownloadPill bridge={bridge} />
        </>,
      );
    });
    const pill = container.querySelector<HTMLButtonElement>("[data-browser-downloads-pill]");
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toContain("1");
    expect(list).toHaveBeenCalledTimes(1);

    // Unmounting the root tracker cleanly detaches the IPC listener.
    cleanup();
    cleanup = null;
    expect(offUpdate).toHaveBeenCalledTimes(1);
  });

  it("retains the 20 newest downloads when more than 20 accumulate in a session (R4A-P2-1)", async () => {
    let onUpdateListener: ((record: Goat2PreviewDownloadRecord) => void) | null = null;
    const bridge: Goat2PreviewDownloadsBridge = {
      list: vi.fn().mockResolvedValue([]),
      cancel: vi.fn().mockResolvedValue(true),
      onUpdate: vi.fn((listener) => {
        onUpdateListener = listener;
        return () => undefined;
      }),
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    await act(async () => {
      root.render(<BrowserDownloadPill bridge={bridge} />);
    });

    await act(async () => {
      for (let i = 1; i <= 25; i += 1) {
        onUpdateListener?.({
          id: `dl-${i}`,
          url: `https://files.example.test/file-${i}.bin`,
          filename: `file-${i}.bin`,
          mimeType: "application/octet-stream",
          savePath: `/tmp/file-${i}.bin`,
          totalBytes: 100,
          receivedBytes: 100,
          state: "completed",
          startedAt: 1000 + i,
          completedAt: 2000 + i,
          webContentsId: 7,
        });
      }
    });

    const pill = container.querySelector<HTMLButtonElement>("[data-browser-downloads-pill]");
    expect(pill?.textContent).toContain("20");
    await act(async () => {
      pill?.click();
    });

    const rows = [...document.body.querySelectorAll<HTMLElement>("[data-download-row]")].map((el) =>
      el.getAttribute("data-download-row"),
    );
    expect(rows).toHaveLength(20);
    expect(rows[0]).toBe("dl-25");
    expect(rows[1]).toBe("dl-24");
    expect(rows[19]).toBe("dl-6");
    expect(rows).not.toContain("dl-1");
    expect(rows).not.toContain("dl-5");
  });
});

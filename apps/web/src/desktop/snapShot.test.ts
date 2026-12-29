// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  DesktopSnapShotCaptureResult,
  DesktopSnapShotState,
} from "../env.d.ts";
import {
  BROWSER_SNAPSHOT_UNSUPPORTED_REASON,
  NON_MAC_SNAPSHOT_UNSUPPORTED_REASON,
  captureDesktopSnapShot,
  dismissSnapShotFeedback,
  formatSnapShotContextBlock,
  formatSnapShotErrorMessage,
  formatSnapShotShortcutLabel,
  getDesktopSnapShotPlatformInfo,
  getSnapShotUiState,
  handleIncomingSnapShotEvent,
  openSnapShotPermissionSettings,
  refreshSnapShotState,
  registerActiveSnapShotComposer,
  resetSnapShotStoreForTest,
  snapShotResultToFile,
  updateDesktopSnapShotSettings,
  type SnapShotBridge,
  type SnapShotCaptureSuccess,
} from "./snapShot.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";

// Minimal 8-byte PNG header in base64: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
const PNG_HEADER_BASE64 = "iVBORw0KGgo=";

function sampleState(overrides: Partial<DesktopSnapShotState> = {}): DesktopSnapShotState {
  return {
    supported: true,
    platform: "darwin",
    unsupportedReason: null,
    screenRecordingStatus: "granted",
    accessibilityGranted: true,
    shortcutRegistered: true,
    shortcutError: null,
    capturing: false,
    settings: {
      enabled: true,
      shortcut: "CommandOrControl+Shift+2",
      includeAccessibility: true,
      defaultMode: "interactive",
      playSound: true,
    },
    ...overrides,
  };
}

function sampleCapture(overrides: Partial<SnapShotCaptureSuccess> = {}): SnapShotCaptureSuccess {
  return {
    ok: true,
    mimeType: "image/png",
    mode: "interactive",
    byteLength: 8,
    base64: PNG_HEADER_BASE64,
    context: {
      appName: "Visual Studio Code",
      windowTitle: "snapShot.ts — goat2",
      bundleId: "com.microsoft.VSCode",
      accessibilitySummary: "Editor focused on line 42",
      capturedAt: "2026-12-02T14:22:57.000Z",
    },
    ...overrides,
  };
}

beforeEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  resetSnapShotStoreForTest();
});

afterEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  resetSnapShotStoreForTest();
  vi.restoreAllMocks();
});

describe("desktop/snapShot store & helpers", () => {
  it("converts base64 PNG capture results into a File with sanitized filename and exact bytes", async () => {
    const file = snapShotResultToFile(sampleCapture());
    expect(file.type).toBe("image/png");
    expect(file.name).toBe("snapshot-visual-studio-code-20261202-142257.png");
    expect(file.size).toBe(8);
    const bytes = new Uint8Array(await file.arrayBuffer());
    expect(Array.from(bytes)).toEqual([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

    const withoutApp = snapShotResultToFile(
      sampleCapture({
        mode: "window",
        context: { capturedAt: "2026-12-02T15:00:00.000Z" },
      }),
    );
    expect(withoutApp.name).toBe("snapshot-window-20261202-150000.png");
  });

  it("formats structured SnapShot context blocks cleanly for full and partial metadata", () => {
    expect(
      formatSnapShotContextBlock({
        appName: "Safari",
        windowTitle: "GOAT Docs",
        bundleId: "com.apple.Safari",
        accessibilitySummary: "Address bar focused",
        capturedAt: "2026-12-02T14:22:57.000Z",
      }),
    ).toBe(
      [
        "[SnapShot Context]",
        "App: Safari",
        "Window: GOAT Docs",
        "Bundle ID: com.apple.Safari",
        "Accessibility: Address bar focused",
      ].join("\n"),
    );

    expect(
      formatSnapShotContextBlock({
        appName: "Terminal",
        capturedAt: "2026-12-02T14:22:57.000Z",
      }),
    ).toBe("[SnapShot Context]\nApp: Terminal");

    expect(
      formatSnapShotContextBlock({
        capturedAt: "2026-12-02T14:22:57.000Z",
      }),
    ).toBe("[SnapShot Context · 2026-12-02T14:22:57.000Z]");
  });

  it("formats shortcut labels for macOS glyphs and non-macOS text", () => {
    expect(formatSnapShotShortcutLabel("CommandOrControl+Shift+2", true)).toBe("⌘⇧2");
    expect(formatSnapShotShortcutLabel("CommandOrControl+Shift+2", false)).toBe("Ctrl+Shift+2");
    expect(formatSnapShotShortcutLabel("CommandOrControl+Alt+S", true)).toBe("⌘⌥S");
    expect(formatSnapShotShortcutLabel("CommandOrControl+Alt+S", false)).toBe("Ctrl+Alt+S");
    expect(formatSnapShotShortcutLabel("Control+Option+Shift+6", true)).toBe("⌃⌥⇧6");
  });

  it("reports honest platform info for browser, Linux desktop, and macOS desktop", async () => {
    expect(getDesktopSnapShotPlatformInfo()).toEqual({
      isDesktop: false,
      isMac: false,
      supported: false,
      unsupportedReason: BROWSER_SNAPSHOT_UNSUPPORTED_REASON,
    });

    const linuxBridge: SnapShotBridge = {
      platform: "linux",
      getSnapShotState: vi.fn(async () =>
        sampleState({
          supported: false,
          platform: "linux",
          unsupportedReason: "Linux snapshots are not yet supported.",
        }),
      ),
    };
    expect(getDesktopSnapShotPlatformInfo(linuxBridge)).toEqual({
      isDesktop: true,
      isMac: false,
      supported: false,
      unsupportedReason: NON_MAC_SNAPSHOT_UNSUPPORTED_REASON,
    });

    await refreshSnapShotState(linuxBridge);
    expect(getDesktopSnapShotPlatformInfo(linuxBridge)).toEqual({
      isDesktop: true,
      isMac: false,
      supported: false,
      unsupportedReason: "Linux snapshots are not yet supported.",
    });

    resetSnapShotStoreForTest();
    const macBridge: SnapShotBridge = {
      platform: "darwin",
      captureMacSnapShot: vi.fn(async () => sampleCapture()),
      getSnapShotState: vi.fn(async () => sampleState()),
    };
    expect(getDesktopSnapShotPlatformInfo(macBridge)).toEqual({
      isDesktop: true,
      isMac: true,
      supported: true,
      unsupportedReason: null,
    });
  });

  it("never silently no-ops when capturing in browser without desktop bridge", async () => {
    const result = await captureDesktopSnapShot();
    expect(result).toEqual({
      ok: false,
      code: "UNSUPPORTED_PLATFORM",
      message: BROWSER_SNAPSHOT_UNSUPPORTED_REASON,
    });
    const ui = getSnapShotUiState();
    expect(ui.status).toBe("error");
    expect(ui.errorCode).toBe("UNSUPPORTED_PLATFORM");
    expect(ui.feedbackMessage).toBe(BROWSER_SNAPSHOT_UNSUPPORTED_REASON);
  });

  it("handles permission denied, opens permission guide with system settings fallback, and handles cancel & thrown IPC errors", async () => {
    const openPermissionGuide = vi.fn(async () => true);
    const openSystemSettings = vi.fn(async () => true);
    const captureMacSnapShot = vi.fn<NonNullable<SnapShotBridge["captureMacSnapShot"]>>();

    const bridge: SnapShotBridge = {
      platform: "darwin",
      captureMacSnapShot,
      openPermissionGuide,
      openSystemSettings,
    };

    // 1. Permission denied
    captureMacSnapShot.mockResolvedValueOnce({
      ok: false,
      code: "SCREEN_RECORDING_PERMISSION_DENIED",
      message: "denied",
      accessStatus: "denied",
    });
    const denied = await captureDesktopSnapShot({ mode: "interactive" }, bridge);
    expect(denied.ok).toBe(false);
    expect(getSnapShotUiState().status).toBe("error");
    expect(getSnapShotUiState().errorCode).toBe("SCREEN_RECORDING_PERMISSION_DENIED");
    expect(getSnapShotUiState().accessStatus).toBe("denied");
    expect(getSnapShotUiState().feedbackMessage).toContain("Screen Recording permission");

    // Open permission settings prefers openPermissionGuide, aimed at GOAT 2 itself (it runs screencapture),
    // so the desktop never substitutes the Computer Use helper app.
    expect(await openSnapShotPermissionSettings("screen-recording", bridge)).toBe(true);
    expect(openPermissionGuide).toHaveBeenCalledWith("screen-recording", { self: true });
    expect(openSystemSettings).not.toHaveBeenCalled();

    // Falls back to openSystemSettings when openPermissionGuide is absent
    expect(
      await openSnapShotPermissionSettings("accessibility", {
        platform: "darwin",
        openSystemSettings,
      }),
    ).toBe(true);
    expect(openSystemSettings).toHaveBeenCalledWith("accessibility", { self: true });

    // 2. Cancelled
    captureMacSnapShot.mockResolvedValueOnce({
      ok: false,
      code: "CAPTURE_CANCELLED",
      message: "user pressed escape",
    });
    const cancelled = await captureDesktopSnapShot(undefined, bridge);
    expect(cancelled.ok).toBe(false);
    expect(getSnapShotUiState().status).toBe("cancelled");
    expect(getSnapShotUiState().feedbackMessage).toBe("Snapshot cancelled.");

    // 3. Thrown IPC exception is never swallowed
    captureMacSnapShot.mockRejectedValueOnce(new Error("IPC channel closed"));
    const failed = await captureDesktopSnapShot(undefined, bridge);
    expect(failed).toEqual({
      ok: false,
      code: "CAPTURE_FAILED",
      message: "Snapshot failed: IPC channel closed",
    });
    expect(getSnapShotUiState().status).toBe("error");
    expect(getSnapShotUiState().errorCode).toBe("CAPTURE_FAILED");
    expect(getSnapShotUiState().feedbackMessage).toBe("Snapshot failed: IPC channel closed");

    dismissSnapShotFeedback();
    expect(getSnapShotUiState().status).toBe("idle");
    expect(getSnapShotUiState().feedbackMessage).toBeNull();
  });

  it("updates store cleanly on refresh/update settings and surfaces thrown errors", async () => {
    const initial = sampleState();
    const updated = sampleState({
      settings: { ...initial.settings, defaultMode: "window" },
    });
    const bridge: SnapShotBridge = {
      platform: "darwin",
      getSnapShotState: vi.fn(async () => initial),
      updateSnapShotSettings: vi.fn(async () => updated),
    };

    expect(await refreshSnapShotState(bridge)).toEqual(initial);
    expect(getSnapShotUiState().state).toEqual(initial);

    const res = await updateDesktopSnapShotSettings({ defaultMode: "window" }, bridge);
    expect(res).toEqual({ ok: true, state: updated });
    expect(getSnapShotUiState().state?.settings.defaultMode).toBe("window");

    const failingBridge: SnapShotBridge = {
      platform: "darwin",
      updateSnapShotSettings: vi.fn(async () => {
        throw new Error("shortcut rejected");
      }),
    };
    const errRes = await updateDesktopSnapShotSettings({ shortcut: "Bad" }, failingBridge);
    expect(errRes).toEqual({ ok: false, message: "shortcut rejected" });
    expect(getSnapShotUiState().status).toBe("error");
    expect(getSnapShotUiState().feedbackMessage).toContain("shortcut rejected");
  });

  it("delivers shortcut captures to active composer stack, queues pending captures when unmounted, and ignores duplicate composer events", () => {
    const firstCapture = sampleCapture({
      context: { appName: "Terminal", capturedAt: "2026-12-02T14:25:00.000Z" },
    });
    const secondCapture = sampleCapture({
      context: { appName: "Finder", capturedAt: "2026-12-02T14:26:00.000Z" },
    });
    const thirdCapture = sampleCapture({
      context: { appName: "Safari", capturedAt: "2026-12-02T14:27:00.000Z" },
    });

    // No composer mounted: shortcut capture queues in pendingDeliveries
    handleIncomingSnapShotEvent({
      type: "captured",
      source: "shortcut",
      result: firstCapture,
    });
    expect(getSnapShotUiState().pendingDeliveries).toEqual([firstCapture]);
    expect(getSnapShotUiState().feedbackMessage).toBe(
      "Snapshot captured — open a thread to attach it.",
    );

    // Parent composer mounts -> immediately flushes pendingDeliveries
    const parentReceived: DesktopSnapShotCaptureResult[] = [];
    const unregisterParent = registerActiveSnapShotComposer((result) => {
      parentReceived.push(result);
    });
    expect(parentReceived).toEqual([firstCapture]);
    expect(getSnapShotUiState().pendingDeliveries).toEqual([]);

    // Side composer mounts on top of parent -> receives next shortcut capture
    const sideReceived: DesktopSnapShotCaptureResult[] = [];
    const unregisterSide = registerActiveSnapShotComposer((result) => {
      sideReceived.push(result);
    });
    handleIncomingSnapShotEvent({
      type: "captured",
      source: "shortcut",
      result: secondCapture,
    });
    expect(sideReceived).toEqual([secondCapture]);
    expect(parentReceived).toEqual([firstCapture]);

    // Unmounting side composer restores parent composer as active target
    unregisterSide();
    handleIncomingSnapShotEvent({
      type: "captured",
      source: "shortcut",
      result: thirdCapture,
    });
    expect(parentReceived).toEqual([firstCapture, thirdCapture]);

    // source === "composer" updates lastCapture without duplicate delivery to composer handler
    handleIncomingSnapShotEvent({
      type: "captured",
      source: "composer",
      result: secondCapture,
    });
    expect(parentReceived).toHaveLength(2);
    expect(getSnapShotUiState().lastCapture?.context?.appName).toBe("Finder");

    unregisterParent();
  });

  it("plays Web Audio feedback when playSound is enabled, stays silent when disabled, and preserves capturing status across overlapping state refresh", async () => {
    let audioCtxCreated = 0;
    const origAudioContext = window.AudioContext;
    class FakeAudioContext {
      currentTime = 0;
      destination = {};
      constructor() {
        audioCtxCreated += 1;
      }
      createOscillator() {
        return {
          type: "sine",
          frequency: { setValueAtTime: () => {} },
          connect: () => {},
          start: () => {},
          stop: () => {},
        };
      }
      createGain() {
        return {
          gain: {
            setValueAtTime: () => {},
            linearRampToValueAtTime: () => {},
            exponentialRampToValueAtTime: () => {},
          },
          connect: () => {},
        };
      }
      close() {
        return Promise.resolve();
      }
    }
    Object.defineProperty(window, "AudioContext", { configurable: true, writable: true, value: FakeAudioContext });

    try {
      const gate: { release: ((res: DesktopSnapShotCaptureResult) => void) | null } = { release: null };
      const baseState = {
        supported: true,
        platform: "darwin",
        unsupportedReason: null,
        screenRecordingStatus: "granted" as const,
        accessibilityGranted: true,
        shortcutRegistered: false,
        shortcutError: null,
        capturing: false,
        settings: {
          enabled: false,
          shortcut: "CommandOrControl+Shift+2",
          includeAccessibility: true,
          defaultMode: "interactive" as const,
          playSound: true,
        },
      };
      const bridge = {
        platform: "darwin",
        getSnapShotState: vi.fn().mockResolvedValue(baseState),
        captureMacSnapShot: vi.fn(
          () =>
            new Promise<DesktopSnapShotCaptureResult>((resolve) => {
              gate.release = resolve;
            }),
        ),
      };

      const capturePromise = captureDesktopSnapShot({ mode: "interactive" }, bridge);
      expect(getSnapShotUiState().status).toBe("capturing");

      // Overlapping getSnapShotState returning capturing: false must NOT clobber active local capture
      await refreshSnapShotState(bridge);
      expect(getSnapShotUiState().status).toBe("capturing");

      gate.release?.({
        ok: true,
        mimeType: "image/png",
        mode: "interactive",
        byteLength: 12,
        base64: "iVBORw0KGgo=",
      });
      await capturePromise;
      expect(getSnapShotUiState().status).toBe("captured");
      expect(audioCtxCreated).toBe(1);

      // Disable playSound and verify second capture stays silent
      handleIncomingSnapShotEvent({
        type: "state",
        state: { ...baseState, settings: { ...baseState.settings, playSound: false } },
      });
      const silentBridge = {
        platform: "darwin",
        captureMacSnapShot: vi.fn().mockResolvedValue({
          ok: true,
          mimeType: "image/png",
          mode: "interactive",
          byteLength: 12,
          base64: "iVBORw0KGgo=",
        }),
      };
      await captureDesktopSnapShot({ mode: "interactive" }, silentBridge);
      expect(audioCtxCreated).toBe(1);
    } finally {
      Object.defineProperty(window, "AudioContext", { configurable: true, writable: true, value: origAudioContext });
    }
  });
});

describe("SnapShot copy in another language", () => {
  afterEach(() => {
    setWebLocaleForTest(null);
  });

  it("reads unsupported reasons and errors from the ko catalog", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    expect(getDesktopSnapShotPlatformInfo(null).unsupportedReason).toBe(
      "데스크톱 스냅샷은 macOS의 GOAT 데스크톱 앱에서 쓸 수 있어요.",
    );
    expect(formatSnapShotErrorMessage("CAPTURE_BUSY")).toBe("다른 스냅샷을 찍고 있어요. 먼저 끝내거나 취소해 주세요.");
    expect(formatSnapShotErrorMessage("CAPTURE_FAILED", "boom")).toBe("스냅샷을 찍지 못했어요: boom");
  });

  it("keeps translated snapshot size units and decimal precision in French", async () => {
    setWebLocaleForTest("fr");
    await loadWebLocale("fr");
    handleIncomingSnapShotEvent({
      type: "captured",
      source: "composer",
      result: sampleCapture({ byteLength: Math.round(1.5 * 1024 * 1024) }),
    });
    expect(getSnapShotUiState().feedbackMessage).toContain("1,50 Mo");
    handleIncomingSnapShotEvent({
      type: "captured",
      source: "composer",
      result: sampleCapture({ byteLength: 2048 }),
    });
    expect(getSnapShotUiState().feedbackMessage).toContain("2,0 Ko");
  });
});

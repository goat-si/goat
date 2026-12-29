// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  installMacSnapShotIpc,
  type InstallMacSnapShotIpcOptions,
  type MacSnapShotIpcEvent,
  type MacSnapShotIpcMain,
  type MacSnapShotOptions,
  type SnapShotBroadcastTarget,
} from "../../../desktop/src/snapShot/index.ts";
import { IPC_CHANNELS } from "../../../desktop/src/ipcChannels.ts";
import {
  appendSnapShotContextToMessage,
  handleIncomingSnapShotEvent,
  resetSnapShotStoreForTest,
  snapShotResultToFile,
  updateDesktopSnapShotSettings,
  type SnapShotCaptureSuccess,
} from "../desktop/snapShot.ts";
import type {
  DesktopSnapShotEvent,
  DesktopSnapShotSettingsPatch,
  DesktopSnapShotState,
  Goat2DesktopBridge,
} from "../env.d.ts";
import type { ComposerUploadItem, ComposerUploads } from "../useComposerAttachmentUploads.ts";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { ComposerPromptEditor } from "./ComposerPromptEditor.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// ProseMirror may measure a text Range during its deferred DOM observer flush,
// including after React unmounts the editor. jsdom has no Range geometry.
if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
}
if (!Range.prototype.getBoundingClientRect) {
  Range.prototype.getBoundingClientRect = () => new DOMRect();
}

const VALID_PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d]);

/** A desktop SnapShot state with Settings > SnapShots > Enable SnapShots on (the composer button needs it). */
function enabledSnapShotState(platform: string): DesktopSnapShotState {
  const supported = platform === "darwin";
  return {
    supported,
    platform,
    unsupportedReason: supported ? null : "macOS only",
    screenRecordingStatus: "granted",
    accessibilityGranted: true,
    shortcutRegistered: false,
    shortcutError: null,
    capturing: false,
    settings: { enabled: true, shortcut: "CommandOrControl+Shift+2", includeAccessibility: true, defaultMode: "interactive", playSound: false },
  };
}

const settleSnapShotState = () => act(async () => { for (let i = 0; i < 5; i += 1) await Promise.resolve(); });

let host: HTMLDivElement;
let root: Root;

type CaptureOptions = Omit<InstallMacSnapShotIpcOptions, "ipcMain" | "isTrustedInvoke" | "deps">;

function installCaptureIpc(directory: string, options: CaptureOptions) {
  const handlers = new Map<string, (event: MacSnapShotIpcEvent, ...args: unknown[]) => unknown>();
  const ipcMain: MacSnapShotIpcMain = {
    handle(channel, listener) {
      handlers.set(channel, listener);
    },
    removeHandler(channel) {
      handlers.delete(channel);
    },
  };
  const controller = installMacSnapShotIpc({
    ipcMain,
    isTrustedInvoke: () => true,
    deps: {
      platform: "darwin",
      checkScreenRecordingAccess: () => "granted",
      mkdtemp: async () => directory,
      execFile: async () => ({ stdout: "", stderr: "" }),
      readFile: async () => VALID_PNG,
      rm: async () => undefined,
    },
    ...options,
  });
  return { controller, handlers };
}

function broadcastTargets(events?: DesktopSnapShotEvent[]): () => SnapShotBroadcastTarget[] {
  return () => [{
    isDestroyed: () => false,
    send: (channel, payload) => {
      if (channel === IPC_CHANNELS.SNAPSHOT_EVENT) {
        events?.push(payload as DesktopSnapShotEvent);
        handleIncomingSnapShotEvent(payload as DesktopSnapShotEvent);
      }
    },
  }];
}

function desktopBridge(platform: string): Goat2DesktopBridge {
  return { platform, revealWindow: async () => undefined, setNotificationBadge: async () => undefined };
}

function installDesktopBridge(options: CaptureOptions = {}) {
  const { controller, handlers } = installCaptureIpc("/tmp/fake-snapshot-dir", {
    checkAccessibilityAccess: () => true,
    getBroadcastTargets: () => [],
    ...options,
  });
  const trustedEvent: MacSnapShotIpcEvent = { sender: {}, senderFrame: {} };
  window.goat2Desktop = {
    ...desktopBridge("darwin"),
    captureMacSnapShot: (options: MacSnapShotOptions) =>
      Promise.resolve(
        handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE)!(trustedEvent, options),
      ) as ReturnType<NonNullable<Goat2DesktopBridge["captureMacSnapShot"]>>,
    getSnapShotState: () =>
      Promise.resolve(
        handlers.get(IPC_CHANNELS.SNAPSHOT_GET_STATE)!(trustedEvent),
      ) as Promise<DesktopSnapShotState>,
    updateSnapShotSettings: (patch: DesktopSnapShotSettingsPatch) =>
      Promise.resolve(
        handlers.get(IPC_CHANNELS.SNAPSHOT_UPDATE_SETTINGS)!(trustedEvent, patch),
      ) as Promise<DesktopSnapShotState>,
    onSnapShotEvent: () => () => {},
  };

  return controller;
}

const snapShotButton = () => host.querySelector<HTMLButtonElement>('[data-composer-snapshot-button="true"]');

function clickAndSettle(button: HTMLButtonElement) {
  return act(async () => {
    button.click();
    await Promise.resolve();
  });
}

function createFakeComposerUploads() {
  let items: ComposerUploadItem[] = [];
  const listeners = new Set<() => void>();
  const notify = () => {
    for (const listener of listeners) listener();
  };

  const uploads: ComposerUploads = {
    available: true,
    add: (files) => {
      const next = files.map((file, idx) => ({
        id: `file-${items.length + idx + 1}`,
        type: "image" as const,
        name: file.name,
        mimeType: file.type || "image/png",
        sizeBytes: file.size,
        previewUrl: "blob:snapshot-preview",
        status: "ready" as const,
      }));
      items = [...items, ...next];
      notify();
    },
    addSnapShot: (result: SnapShotCaptureSuccess) => {
      const file = snapShotResultToFile(result);
      items = [
        ...items,
        {
          id: `snap-${items.length + 1}`,
          type: "image",
          name: file.name,
          mimeType: file.type,
          sizeBytes: file.size,
          previewUrl: "blob:snapshot-preview",
          status: "ready",
          ...(result.context ? { snapShotContext: result.context } : {}),
        },
      ];
      notify();
    },
    remove: (id) => {
      items = items.filter((item) => item.id !== id);
      notify();
    },
    retry: () => {},
    clearSent: () => {
      items = [];
      notify();
    },
    get items() {
      return items;
    },
    attachments: [],
    pending: false,
    hasFailed: false,
  };

  return {
    uploads,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getItems: () => items,
  };
}

function renderComposer() {
  const uploadsHarness = createFakeComposerUploads();
  function Harness() {
    const [, setTick] = useState(0);
    const [draft, setDraft] = useState("Inspect this layout");

    return createElement(V1ThreadComposer, {
      variant: "thread",
      runtimeMode: "full-access",
      onRuntimeModeChange: () => {},
      attachments: uploadsHarness.uploads,
      picker: createElement("span", { "data-test-picker": "true" }, "Model"),
      send: createElement(
        "button",
        {
          type: "button",
          "data-test-send": "true",
          onClick: () => setTick((t) => t + 1),
        },
        "Send",
      ),
      input: createElement(ComposerPromptEditor, {
        value: draft,
        placeholder: "Ask anything",
        ariaLabel: "Message",
        sendShortcut: "enter",
        richTextEnabled: true,
        onChange: setDraft,
        onSubmit: () => {},
      }),
    });
  }

  const rerender = () => act(() => root.render(createElement(Harness)));
  uploadsHarness.subscribe(() => rerender());
  rerender();
  return uploadsHarness;
}

beforeEach(() => {
  resetSnapShotStoreForTest();
  delete (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop;
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: (query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  resetSnapShotStoreForTest();
  delete (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop;
  vi.restoreAllMocks();
});

describe("Composer SnapShot end-to-end wiring (Web UI -> desktopBridge -> ipc.ts -> MacSnapShot)", () => {
  it("captures via real installMacSnapShotIpc + MacSnapShot from Composer without reading GOAT's own frontmost context", async () => {
    const sentEvents: DesktopSnapShotEvent[] = [];
    let contextReadCalls = 0;

    const controller = installDesktopBridge({
      initialSettings: { ...enabledSnapShotState("darwin").settings, playSound: true },
      readActiveWindowContext: async () => {
        contextReadCalls += 1;
        return {
          appName: "GOAT",
          windowTitle: "Private Thread",
          capturedAt: "2026-12-02T14:30:00.000Z",
        };
      },
      getBroadcastTargets: broadcastTargets(sentEvents),
    });

    const uploadsHarness = renderComposer();
    await settleSnapShotState();

    const button = snapShotButton()!;
    expect(button).not.toBeNull();
    expect(button.disabled).toBe(false);

    await act(async () => {
      button.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    // Composer click must NEVER attach GOAT's own frontmost window as captured context.
    expect(contextReadCalls).toBe(0);

    const items = uploadsHarness.getItems();
    expect(items).toHaveLength(1);
    expect(items[0]?.mimeType).toBe("image/png");
    expect(items[0]?.name).toMatch(/^snapshot-interactive-.*\.png$/);
    expect(items[0]?.snapShotContext).toBeUndefined();
    expect(host.querySelector('[data-snapshot-context-badge="true"]')).toBeNull();

    // Feedback strip reflects captured status and IPC broadcast events were delivered
    expect(host.querySelector('[data-composer-snapshot-feedback="captured"]')).not.toBeNull();
    expect(sentEvents.map((e) => e.type)).toEqual(["capturing", "captured"]);

    // Outgoing message remains clean when no external context was attached
    expect(appendSnapShotContextToMessage("Fix the alignment here", items)).toBe("Fix the alignment here");

    controller.dispose();
  });

  it("delivers global shortcut snapshots with external app + accessibility context directly to the active mounted composer", async () => {
    let revealed = 0;
    const { controller } = installCaptureIpc("/tmp/fake-shortcut-dir", {
      initialSettings: { ...enabledSnapShotState("darwin").settings, playSound: true },
      readActiveWindowContext: async () => ({
        appName: "Figma",
        windowTitle: "Design System",
        bundleId: "com.figma.Desktop",
        accessibilitySummary: "Frame: Header Bar\nButton: Export PNG",
        capturedAt: "2026-12-02T14:35:00.000Z",
      }),
      revealMainWindow: () => {
        revealed += 1;
      },
      getBroadcastTargets: broadcastTargets(),
    });

    window.goat2Desktop = desktopBridge("darwin");

    const uploadsHarness = renderComposer();

    await act(async () => {
      await controller.triggerShortcutCapture();
    });

    expect(revealed).toBe(1);
    const items = uploadsHarness.getItems();
    expect(items).toHaveLength(1);
    expect(items[0]?.name).toBe("snapshot-figma-20261202-143500.png");
    expect(items[0]?.snapShotContext?.appName).toBe("Figma");
    expect(items[0]?.snapShotContext?.windowTitle).toBe("Design System");
    expect(items[0]?.snapShotContext?.accessibilitySummary).toContain("Button: Export PNG");

    const badge = host.querySelector('[data-snapshot-context-badge="true"]');
    expect(badge?.textContent).toContain("Figma");
    expect(badge?.textContent).toContain("Design System");
    expect(host.querySelector('[data-snapshot-context-trigger="true"]')).not.toBeNull();

    const outgoing = appendSnapShotContextToMessage("Fix the alignment here", items);
    expect(outgoing).toContain("Fix the alignment here");
    expect(outgoing).toContain("[SnapShot Context]");
    expect(outgoing).toContain("App: Figma");
    expect(outgoing).toContain("Window: Design System");
    expect(outgoing).toContain("Accessibility: Frame: Header Bar");

    controller.dispose();
  });

  it("surfaces Screen Recording permission error with Open Settings action and handles cancel cleanly", async () => {
    const openPermissionGuide = vi.fn(async () => true);
    const captureMacSnapShot = vi
      .fn()
      .mockResolvedValueOnce({
        ok: false,
        code: "SCREEN_RECORDING_PERMISSION_DENIED",
        message: "Screen Recording permission is required (status: denied)",
        accessStatus: "denied",
      })
      .mockResolvedValueOnce({
        ok: false,
        code: "CAPTURE_CANCELLED",
        message: "screen capture was cancelled by user",
      });

    window.goat2Desktop = {
      ...desktopBridge("darwin"),
      openPermissionGuide,
      captureMacSnapShot,
      getSnapShotState: async () => enabledSnapShotState("darwin"),
    };

    renderComposer();
    await settleSnapShotState();

    const button = snapShotButton()!;
    await clickAndSettle(button);

    const alert = host.querySelector('[data-composer-snapshot-feedback="error"]');
    expect(alert).not.toBeNull();
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toContain("Screen Recording permission");

    const openSettingsBtn = host.querySelector<HTMLButtonElement>('[data-snapshot-open-settings="screen-recording"]');
    expect(openSettingsBtn).not.toBeNull();
    await clickAndSettle(openSettingsBtn!);
    // SnapShot's grantee is GOAT 2 itself, never the Computer Use helper.
    expect(openPermissionGuide).toHaveBeenCalledWith("screen-recording", { self: true });

    // Second click cancels: calm status notice (not an error), dismissible
    await clickAndSettle(button);
    const cancelled = host.querySelector('[data-composer-snapshot-feedback="cancelled"]');
    expect(cancelled).not.toBeNull();
    expect(cancelled?.getAttribute("role")).toBe("status");
    expect(cancelled?.textContent).toContain("cancelled");

    const dismissBtn = host.querySelector<HTMLButtonElement>('[data-snapshot-dismiss="true"]');
    expect(dismissBtn).not.toBeNull();
    act(() => dismissBtn!.click());
    expect(host.querySelector("[data-composer-snapshot-feedback]")).toBeNull();
  });

  it("shows explicit fallback messaging on non-macOS hosts instead of silently no-oping", async () => {
    window.goat2Desktop = {
      ...desktopBridge("linux"),
      captureMacSnapShot: async () => ({
        ok: false,
        code: "UNSUPPORTED_PLATFORM",
        message: "macOS snapshot capture is only supported on darwin (got linux)",
      }),
      getSnapShotState: async () => enabledSnapShotState("linux"),
    };

    const uploadsHarness = renderComposer();
    await settleSnapShotState();

    const button = snapShotButton()!;
    expect(button.getAttribute("data-snapshot-supported")).toBe("false");

    await clickAndSettle(button);

    const feedback = host.querySelector('[data-composer-snapshot-feedback="error"]');
    expect(feedback).not.toBeNull();
    expect(feedback?.textContent).toContain("macOS");
    expect(uploadsHarness.getItems()).toHaveLength(0);
  });
});

describe("Composer SnapShot button is off until Settings > SnapShots enables it (owner 2026-12-05)", () => {
  it("shows no Take snapshot button with default settings, in the desktop app and in a browser", async () => {
    const controller = installDesktopBridge();
    renderComposer();
    await settleSnapShotState();
    expect(snapShotButton()).toBeNull();
    expect(host.querySelector('[aria-label="Take snapshot"]')).toBeNull();
    controller.dispose();
    act(() => root.unmount());
    delete (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop;
    resetSnapShotStoreForTest();
    root = createRoot(host);
    renderComposer();
    await settleSnapShotState();
    expect(snapShotButton()).toBeNull();
  });

  it("shows the Take snapshot button once Enable SnapShots is turned on", async () => {
    const controller = installDesktopBridge();
    renderComposer();
    await settleSnapShotState();
    expect(snapShotButton()).toBeNull();
    await act(async () => { await updateDesktopSnapShotSettings({ enabled: true }); });
    await settleSnapShotState();
    expect(snapShotButton()).not.toBeNull();
    await act(async () => { await updateDesktopSnapShotSettings({ enabled: false }); });
    await settleSnapShotState();
    expect(snapShotButton()).toBeNull();
    controller.dispose();
  });
});


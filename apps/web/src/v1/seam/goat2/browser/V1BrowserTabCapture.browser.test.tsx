// P3-B slice 2b: the Browser tab's Capture button on v1's handleCapture, in Chromium with a fake window.goat2Desktop.preview
// (the shared contract with apps/desktop). Click = captureScreenshot and v1's "Screenshot saved" toast; Shift-click =
// recording.startScreencast, the desktop's capture trigger, a real compositor + MediaRecorder on a canvas stream, the
// recording indicator; click again = stopScreencast + save + "Recording saved". A recording.onPrivate event turns the
// compositor's frames into the solid private frame (no page pixel) until it ends.
import { DESKTOP_PREVIEW_RECORDING_CAPTURE_TRIGGER } from "@goat2/contracts";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";

type StateListener = (tabId: string, state: unknown) => void;
type PrivateListener = (event: { tabId: string; private: boolean }) => void;
const stateListeners = new Set<StateListener>();
const privateListeners = new Set<PrivateListener>();
const calls: Array<[string, ...unknown[]]> = [];
const record =
  (name: string) =>
  async (...args: unknown[]) => {
    calls.push([name, ...args]);
  };
const ARTIFACT_PATH = "/tmp/goat2-artifacts/screenshot.png";
const RECORDING_PATH = "/tmp/goat2-artifacts/recording.webm";
const fakePreview = Object.freeze({
  setForwardedShortcuts: record("setForwardedShortcuts"),
  createTab: record("createTab"),
  closeTab: record("closeTab"),
  registerWebview: record("registerWebview"),
  navigate: record("navigate"),
  goBack: record("goBack"),
  goForward: record("goForward"),
  refresh: record("refresh"),
  stopLoading: record("stopLoading"),
  zoomIn: record("zoomIn"),
  zoomOut: record("zoomOut"),
  resetZoom: record("resetZoom"),
  setZoomFactor: record("setZoomFactor"),
  hardReload: record("hardReload"),
  setAudioMuted: record("setAudioMuted"),
  openDevTools: record("openDevTools"),
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: (listener: StateListener) => {
    stateListeners.add(listener);
    return () => stateListeners.delete(listener);
  },
  onOpenLink: () => () => undefined,
  captureScreenshot: async (tabId: string) => {
    calls.push(["captureScreenshot", tabId]);
    return { id: "shot", tabId, path: ARTIFACT_PATH, mimeType: "image/png", sizeBytes: 10, createdAt: "now" };
  },
  revealArtifact: record("revealArtifact"),
  copyArtifactToClipboard: record("copyArtifactToClipboard"),
  recording: {
    startScreencast: async (tabId: string) => {
      calls.push(["startScreencast", tabId]);
      // The desktop arms the display-media handler, then runs the app page's capture trigger (v1 Manager.ts:3048-3122).
      const trigger = Reflect.get(globalThis, DESKTOP_PREVIEW_RECORDING_CAPTURE_TRIGGER) as (id: string) => boolean;
      if (!trigger(tabId)) throw new Error("no pending display-media capture");
    },
    stopScreencast: record("stopScreencast"),
    save: async (tabId: string, mimeType: string, data: Uint8Array) => {
      calls.push(["save", tabId, mimeType, data.byteLength]);
      return { id: "rec", tabId, path: RECORDING_PATH, mimeType, sizeBytes: data.byteLength, createdAt: "now" };
    },
    onInput: () => () => undefined,
    onPrivate: (listener: PrivateListener) => {
      privateListeners.add(listener);
      return () => privateListeners.delete(listener);
    },
  },
});
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({ platform: "darwin", preview: fakePreview });

// The "tab" the desktop streams: a red canvas. getDisplayMedia hands its stream to browserRecording.ts.
const source = document.createElement("canvas");
source.width = 320;
source.height = 180;
const paintSource = () => {
  const context = source.getContext("2d")!;
  context.fillStyle = "#f00";
  context.fillRect(0, 0, source.width, source.height);
};
paintSource();
const sourceStream = source.captureStream(30);
Object.defineProperty(navigator.mediaDevices, "getDisplayMedia", {
  configurable: true,
  value: async () => sourceStream,
});
// The compositor's canvas is the one canvas.captureStream is called on after this point.
const composited: HTMLCanvasElement[] = [];
const originalCaptureStream = HTMLCanvasElement.prototype.captureStream;
HTMLCanvasElement.prototype.captureStream = function (this: HTMLCanvasElement, frameRate?: number) {
  composited.push(this);
  return originalCaptureStream.call(this, frameRate);
};

// Loaded after the fake bridge exists: the bridge seam reads window.goat2Desktop.preview once, as v1 reads desktopBridge.
const { useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost, goat2RuntimeTabId } = await import("./Goat2BrowserHost");
const { openGoat2BrowserTab } = await import("../../previewStateStore");

const THREAD = "p3b-browser-capture";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  calls.length = 0;
});

async function mountLoadedTab(tabId: string) {
  openGoat2BrowserTab(ref, tabId, "https://example.com/");
  useRightPanelStore.getState().openBrowser(ref, tabId);
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:1100px;height:600px";
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    root.unmount();
    row.remove();
  });
  root.render(
    <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
      <Goat2BrowserHost />
      <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/p3b" container={row} />
    </V1Boundary>,
  );
  const runtimeTabId = goat2RuntimeTabId(ref, tabId);
  await expect.poll(() => captureButton()).not.toBeNull();
  // Without desktop state the button is disabled (v1 captureDisabled = !desktopOverlay).
  expect(captureButton()!.disabled).toBe(true);
  for (const listener of stateListeners)
    listener(runtimeTabId, {
      tabId: runtimeTabId,
      webContentsId: 7,
      navStatus: { kind: "Success", url: "https://example.com/", title: "Example Domain" },
      canGoBack: false,
      canGoForward: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "none",
      capturing: false,
      updatedAt: "now",
    });
  await expect.poll(() => captureButton()?.disabled).toBe(false);
  return runtimeTabId;
}

const captureButton = () =>
  document.querySelector<HTMLButtonElement>('[aria-label="Capture screenshot"], [aria-label="Stop recording"]');
const toastTexts = () => [...document.querySelectorAll('[data-slot="toast-portal"] *')].map((node) => node.textContent ?? "");
const hasToast = (title: string) => toastTexts().some((textContent) => textContent.includes(title));
const shiftClick = (element: HTMLElement) =>
  element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, shiftKey: true }));
const cornerPixel = (canvas: HTMLCanvasElement) => {
  paintSource();
  return Array.from(canvas.getContext("2d")!.getImageData(2, 2, 1, 1).data.slice(0, 3));
};

it("takes a screenshot on click and shows v1's Screenshot saved toast", async () => {
  const runtimeTabId = await mountLoadedTab("screenshot-tab");
  await userEvent.click(captureButton()!);
  await expect.poll(() => calls.find(([name]) => name === "captureScreenshot")).toEqual(["captureScreenshot", runtimeTabId]);
  await expect.poll(() => hasToast("Screenshot saved")).toBe(true);
  for (const label of ["Copy image", "Copy path", "Reveal in"]) expect(hasToast(label)).toBe(true);
  const copyImage = [...document.querySelectorAll<HTMLButtonElement>('[data-slot="toast-portal"] button')].find(
    (button) => button.textContent === "Copy image",
  )!;
  // A DOM click: in this harness the stand-in <webview> layer sits over the toast viewport for Playwright's hit test.
  copyImage.click();
  await expect.poll(() => calls.find(([name]) => name === "copyArtifactToClipboard")).toEqual([
    "copyArtifactToClipboard",
    ARTIFACT_PATH,
  ]);
});

it("records on Shift-click, draws the private frame while the tab is private, and saves on the next click", async () => {
  const runtimeTabId = await mountLoadedTab("recording-tab");
  composited.length = 0;
  shiftClick(captureButton()!);
  await expect.poll(() => calls.find(([name]) => name === "startScreencast")).toEqual(["startScreencast", runtimeTabId]);
  // Recording: v1's indicator (Stop recording, pulsing dot) and the compositor drawing the page.
  await expect.poll(() => document.querySelector('[aria-label="Stop recording"]')).not.toBeNull();
  expect(document.querySelector('[aria-label="Stop recording"] .bg-destructive')).not.toBeNull();
  await expect.poll(() => composited.length).toBe(1);
  const compositor = composited[0]!;
  await expect.poll(() => cornerPixel(compositor)).toEqual([255, 0, 0]);

  for (const listener of privateListeners) listener({ tabId: runtimeTabId, private: true });
  await expect.poll(() => cornerPixel(compositor)).toEqual([63, 63, 70]);
  for (const listener of privateListeners) listener({ tabId: runtimeTabId, private: false });
  await expect.poll(() => cornerPixel(compositor)).toEqual([255, 0, 0]);

  await userEvent.click(captureButton()!);
  await expect.poll(() => calls.find(([name]) => name === "save")).toBeDefined();
  const save = calls.find(([name]) => name === "save")!;
  expect(save[1]).toBe(runtimeTabId);
  expect(String(save[2])).toMatch(/^video\//);
  expect(save[3]).toBeGreaterThan(0);
  expect(calls.some(([name, id]) => name === "stopScreencast" && id === runtimeTabId)).toBe(true);
  await expect.poll(() => hasToast("Recording saved")).toBe(true);
  expect(hasToast("Copy path")).toBe(true);
  await expect.poll(() => document.querySelector('[aria-label="Capture screenshot"]')).not.toBeNull();
});

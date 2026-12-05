import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: {},
}));
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: {},
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(),
}));
vi.mock("@goat/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: () => ({}),
  squashAtomCommandFailure: (r: unknown) => r,
}));

import {
  mapLiveViewController,
  mapPreviewInputToLiveViewEvent,
  mapUnavailableReason,
} from "./useGoat2LiveViewBridge";
import { previewStreamDocument, previewStreamMessage } from "./preview-stream-document";

describe("useGoat2LiveViewBridge pure mappers", () => {
  it("enforces exact Rust LiveViewInputEvent bounds for mouse, wheel, key, text, probe, history, and reload", () => {
    // Coords clamped to 0..=16_384, buttons masked to 0..=7, clickCount <= 10, modifiers <= 15
    expect(
      mapPreviewInputToLiveViewEvent({
        type: "mouse",
        action: "down",
        x: 20_000,
        y: -50,
        button: "left",
        buttons: 9,
        clickCount: 15,
        modifiers: 20,
      }),
    ).toEqual({
      type: "mouse",
      action: "down",
      x: 16_384,
      y: 0,
      button: "left",
      buttons: 1,
      clickCount: 10,
      modifiers: 15,
    });

    expect(
      mapPreviewInputToLiveViewEvent({
        type: "wheel",
        x: -10,
        y: 19_000,
        deltaX: -40_000,
        deltaY: 40_000,
        modifiers: 1,
      }),
    ).toEqual({
      type: "wheel",
      x: 0,
      y: 16_384,
      deltaX: -32_768,
      deltaY: 32_768,
      modifiers: 1,
    });

    // Key preserves valid \r/\n/\t in text, strips forbidden control chars, and enforces 1..=64 key/code length
    expect(
      mapPreviewInputToLiveViewEvent({
        type: "key",
        action: "down",
        key: "Enter",
        code: "Enter",
        keyCode: 13,
        text: "\r",
        modifiers: 0,
      }),
    ).toEqual({
      type: "key",
      action: "down",
      key: "Enter",
      code: "Enter",
      keyCode: 13,
      text: "\r",
      modifiers: 0,
    });

    expect(
      mapPreviewInputToLiveViewEvent({
        type: "key",
        action: "down",
        key: "\u0000\u001b",
        code: "Escape",
        modifiers: 0,
      }),
    ).toBeNull();

    expect(
      mapPreviewInputToLiveViewEvent({
        type: "key",
        action: "up",
        key: "a".repeat(80),
        code: `KeyA\u0007${"b".repeat(80)}`,
        text: "\u0000\u0007",
        modifiers: 0,
      }),
    ).toEqual({
      type: "key",
      action: "up",
      key: "a".repeat(64),
      code: `KeyA${"b".repeat(60)}`,
      modifiers: 0,
    });

    // Text strips forbidden control chars while preserving \n, \r, \t, and truncates to 10_000 chars
    expect(
      mapPreviewInputToLiveViewEvent({ type: "text", text: "안녕\u0000\t\n\r\u001b세계" }),
    ).toEqual({
      type: "text",
      text: "안녕\t\n\r세계",
    });
    expect(mapPreviewInputToLiveViewEvent({ type: "text", text: "\u0000\u0007\u007f" })).toBeNull();
    expect(mapPreviewInputToLiveViewEvent({ type: "text", text: "" })).toBeNull();
    const longText = mapPreviewInputToLiveViewEvent({
      type: "text",
      text: "x".repeat(12_000),
    });
    expect(longText).toEqual({ type: "text", text: "x".repeat(10_000) });

    expect(mapPreviewInputToLiveViewEvent({ type: "probe", x: -5, y: 20_000 })).toEqual({
      type: "probe",
      x: 0,
      y: 16_384,
    });

    expect(mapPreviewInputToLiveViewEvent({ type: "history", delta: -1 })).toEqual({
      type: "history",
      direction: "back",
    });
    expect(mapPreviewInputToLiveViewEvent({ type: "history", delta: 1 })).toEqual({
      type: "history",
      direction: "forward",
    });

    expect(mapPreviewInputToLiveViewEvent({ type: "reload" })).toEqual({ type: "reload" });
    // Desktop surface blocks browser-only history/reload actions client-side as well
    expect(mapPreviewInputToLiveViewEvent({ type: "history", delta: -1 }, "desktop")).toBeNull();
    expect(mapPreviewInputToLiveViewEvent({ type: "reload" }, "desktop")).toBeNull();
    expect(mapPreviewInputToLiveViewEvent({ type: "text", text: "hi" }, "desktop")).toEqual({
      type: "text",
      text: "hi",
    });
  });

  it("structurally blocks navigate, resize, stopLoading, and dialog inputs (Rule 6)", () => {
    expect(
      mapPreviewInputToLiveViewEvent({ type: "navigate", url: "https://example.com" }),
    ).toBeNull();
    expect(mapPreviewInputToLiveViewEvent({ type: "resize", width: 800, height: 600 })).toBeNull();
    expect(mapPreviewInputToLiveViewEvent({ type: "stopLoading" })).toBeNull();
    expect(mapPreviewInputToLiveViewEvent({ type: "dialog", accept: true })).toBeNull();
  });

  it("maps GOAT 2 LiveViewController variants to GOAT 1 PreviewStreamControl controllers", () => {
    expect(mapLiveViewController("you")).toBe("you");
    expect(mapLiveViewController("agent")).toBe("agent");
    expect(mapLiveViewController("anotherViewer")).toBe("another-viewer");
    expect(mapLiveViewController("none")).toBe("unclaimed");
  });

  it("maps every camelCase PreviewFrameNoPicture variant fail-closed to the right overlay", () => {
    expect(mapUnavailableReason("private")).toBe("private");
    expect(mapUnavailableReason("paused")).toBe("paused");
    expect(mapUnavailableReason("stopped")).toBe("stopped");
    expect(mapUnavailableReason("appNotApproved")).toBe("stopped");
    expect(mapUnavailableReason("screenRecordingNotGranted")).toBe("stopped");
    expect(mapUnavailableReason("unsupported")).toBe("stopped");
    expect(mapUnavailableReason("captureFailed")).toBe("stopped");
    expect(mapUnavailableReason("windowUnknown")).toBe("no_tab");
    expect(mapUnavailableReason("windowGone")).toBe("no_tab");
  });

  it("serializes goat2-bridge configuration and parses ready & bridgeInput messages", () => {
    const html = previewStreamDocument(
      JSON.stringify({
        transport: "goat2-bridge",
        threadId: "thr_1",
        tabId: "active",
        interactive: true,
        allowPictureInPicture: false,
        background: "#111111",
      }),
      "window.GoatPreviewStream={start(){}};",
    );
    expect(html).toContain('"transport":"goat2-bridge"');
    expect(html).toContain('"allowPictureInPicture":false');
    expect(previewStreamMessage(JSON.stringify({ type: "ready" }))).toEqual({ type: "ready" });
    expect(
      previewStreamMessage(
        JSON.stringify({ type: "bridgeInput", input: { type: "reload" } }),
      ),
    ).toEqual({
      type: "bridgeInput",
      input: { type: "reload" },
    });
  });
});

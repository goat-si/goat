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
}));

import {
  mapLiveViewController,
  mapPreviewInputToLiveViewEvent,
  mapUnavailableReason,
} from "./useGoat2LiveViewBridge";
import { previewStreamDocument, previewStreamMessage } from "./preview-stream-document";

describe("useGoat2LiveViewBridge pure mappers", () => {
  it("maps pointer, wheel, key, text, probe, history, and reload inputs with clamping", () => {
    expect(
      mapPreviewInputToLiveViewEvent({
        type: "mouse",
        action: "down",
        x: 123.6,
        y: -40_000,
        button: "left",
        buttons: 99,
        clickCount: 2.4,
        modifiers: 20,
      }),
    ).toEqual({
      type: "mouse",
      action: "down",
      x: 124,
      y: -32_768,
      button: "left",
      buttons: 31,
      clickCount: 2,
      modifiers: 15,
    });

    expect(
      mapPreviewInputToLiveViewEvent({
        type: "wheel",
        x: 10.2,
        y: 20.8,
        deltaX: -15.4,
        deltaY: 80.7,
        modifiers: 1,
      }),
    ).toEqual({
      type: "wheel",
      x: 10,
      y: 21,
      deltaX: -15,
      deltaY: 81,
      modifiers: 1,
    });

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
        action: "up",
        key: "a",
        code: "KeyA",
        modifiers: 0,
      }),
    ).toEqual({
      type: "key",
      action: "up",
      key: "a",
      code: "KeyA",
      modifiers: 0,
    });

    expect(mapPreviewInputToLiveViewEvent({ type: "text", text: "안녕" })).toEqual({
      type: "text",
      text: "안녕",
    });
    expect(mapPreviewInputToLiveViewEvent({ type: "text", text: "" })).toBeNull();

    expect(mapPreviewInputToLiveViewEvent({ type: "probe", x: 50.4, y: 80.6 })).toEqual({
      type: "probe",
      x: 50,
      y: 81,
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

  it("maps every host unavailable reason fail-closed to privacy/pause/stop/no_tab overlays", () => {
    expect(mapUnavailableReason("private")).toBe("private");
    expect(mapUnavailableReason("excluded")).toBe("private");
    expect(mapUnavailableReason("locked")).toBe("private");
    expect(mapUnavailableReason("paused")).toBe("paused");
    expect(mapUnavailableReason("user_in_control")).toBe("paused");
    expect(mapUnavailableReason("stopped")).toBe("stopped");
    expect(mapUnavailableReason("no_permission")).toBe("stopped");
    expect(mapUnavailableReason("not_granted")).toBe("stopped");
    expect(mapUnavailableReason("no_display")).toBe("stopped");
    expect(mapUnavailableReason("no_tab")).toBe("no_tab");
    expect(mapUnavailableReason("no_window")).toBe("no_tab");
  });

  it("serializes goat2-bridge configuration and parses bridgeInput messages", () => {
    const html = previewStreamDocument(
      JSON.stringify({
        transport: "goat2-bridge",
        threadId: "thr_1",
        tabId: "active",
        interactive: true,
        background: "#111111",
      }),
      "window.GoatPreviewStream={start(){}};",
    );
    expect(html).toContain('"transport":"goat2-bridge"');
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

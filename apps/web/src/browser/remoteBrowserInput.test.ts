import { describe, expect, it } from "vitest";

import {
  buildLiveKeyInputEvent,
  clampLiveWheelDelta,
  containImageRect,
  isForbiddenRemoteLiveKey,
  isLivePasteShortcut,
  liveModifiersBitmask,
  mapClientPointToLiveViewport,
  mouseButtonFromPointer,
  resolveRemoteBrowserAddressInput,
  sanitizeLiveInputText,
  shouldSendLivePointerMove,
  siteLabelForUrl,
} from "./remoteBrowserInput";

describe("remoteBrowserInput", () => {
  it("truncates large input by code point while preserving lone surrogates", () => {
    expect(sanitizeLiveInputText("")).toBeNull();
    expect(sanitizeLiveInputText("😀\ud800" + "x".repeat(100_000))).toBe("😀\ud800" + "x".repeat(9_998));
  });
  it("computes letterboxed and pillarboxed object-contain rects accurately", () => {
    // 16:9 media inside a tall 800x800 box -> letterboxed top/bottom (rendered 800x450 at y=175).
    expect(containImageRect(800, 800, 1600, 900)).toEqual({
      x: 0,
      y: 175,
      width: 800,
      height: 450,
    });
    // 4:3 media inside a wide 1200x600 box -> pillarboxed left/right (rendered 800x600 at x=200).
    expect(containImageRect(1200, 600, 800, 600)).toEqual({
      x: 200,
      y: 0,
      width: 800,
      height: 600,
    });
    expect(containImageRect(0, 600, 800, 600)).toBeNull();
  });

  it("maps client coordinates through object-contain margins to host CSS viewport coords", () => {
    // Container at (100, 50) of size 800x800 showing a 960x540 (16:9) frame of a 1440x810 CSS viewport.
    // Rendered image is x:[100..900], y:[225..675] (height 450, top margin 175).
    const box = { left: 100, top: 50, width: 800, height: 800 };

    // Click inside top letterbox margin is rejected when clampToImage is false.
    expect(mapClientPointToLiveViewport(box, 500, 100, 960, 540, 1440, 810)).toBeNull();
    // Same point during an active drag clamps cleanly to top edge (y=0).
    expect(
      mapClientPointToLiveViewport(box, 500, 100, 960, 540, 1440, 810, { clampToImage: true }),
    ).toEqual({ x: 720, y: 0 });

    // Center of rendered image maps to exact center of host viewport (720, 405).
    expect(mapClientPointToLiveViewport(box, 500, 450, 960, 540, 1440, 810)).toEqual({
      x: 720,
      y: 405,
    });

    // Top-left and bottom-right corners of rendered image map to (0, 0) and (1440, 810).
    expect(mapClientPointToLiveViewport(box, 100, 225, 960, 540, 1440, 810)).toEqual({ x: 0, y: 0 });
    expect(mapClientPointToLiveViewport(box, 900, 675, 960, 540, 1440, 810)).toEqual({
      x: 1440,
      y: 810,
    });
  });

  it("blocks forbidden host/window/DevTools shortcuts and lets paste/IME pass through", () => {
    expect(isForbiddenRemoteLiveKey("F12", "F12", 123, 0)).toBe(true);
    expect(isForbiddenRemoteLiveKey("F4", "F4", 115, 1)).toBe(true); // Alt+F4
    expect(isForbiddenRemoteLiveKey("w", "KeyW", 87, 4)).toBe(true); // Cmd+W
    expect(isForbiddenRemoteLiveKey("ˆ", "KeyI", 73, 4 | 1)).toBe(true); // macOS Cmd+Opt+I glyph
    expect(isForbiddenRemoteLiveKey("I", "KeyI", 73, 2 | 8)).toBe(true); // Ctrl+Shift+I
    expect(isForbiddenRemoteLiveKey("c", "KeyC", 67, 4)).toBe(false); // Cmd+C allowed

    // Paste chord returns null from buildLiveKeyInputEvent so native onPaste fires.
    expect(
      isLivePasteShortcut({ key: "v", code: "KeyV", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false }),
    ).toBe(true);
    expect(
      buildLiveKeyInputEvent("down", {
        key: "v",
        code: "KeyV",
        keyCode: 86,
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
      }),
    ).toBeNull();

    // IME composing / Process keys are skipped.
    expect(
      buildLiveKeyInputEvent("down", {
        key: "Process",
        code: "KeyA",
        isComposing: true,
        metaKey: false,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
      }),
    ).toBeNull();

    // Plain printable attaches `text`, while Cmd+A omits `text`.
    expect(
      buildLiveKeyInputEvent("down", {
        key: "a",
        code: "KeyA",
        keyCode: 65,
        metaKey: false,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
      }),
    ).toEqual({
      type: "key",
      action: "down",
      key: "a",
      code: "KeyA",
      keyCode: 65,
      text: "a",
      modifiers: 0,
    });
    expect(
      buildLiveKeyInputEvent("down", {
        key: "a",
        code: "KeyA",
        keyCode: 65,
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
      }),
    ).toEqual({
      type: "key",
      action: "down",
      key: "a",
      code: "KeyA",
      keyCode: 65,
      modifiers: 4,
    });
  });

  it("handles buttons, modifiers, wheel clamping, move throttling, text sanitization, and site labels", () => {
    expect(mouseButtonFromPointer(0)).toBe("left");
    expect(mouseButtonFromPointer(1)).toBe("middle");
    expect(mouseButtonFromPointer(2)).toBe("right");
    expect(liveModifiersBitmask({ altKey: true, ctrlKey: true, metaKey: false, shiftKey: true })).toBe(1 | 2 | 8);
    expect(clampLiveWheelDelta(999_999)).toBe(32_768);
    expect(clampLiveWheelDelta(-999_999)).toBe(-32_768);
    expect(clampLiveWheelDelta(Number.NaN)).toBe(0);
    expect(shouldSendLivePointerMove(100, 120, 40)).toBe(false);
    expect(shouldSendLivePointerMove(100, 140, 40)).toBe(true);
    expect(sanitizeLiveInputText("hello\u0000world\n")).toBe("helloworld\n");
    expect(sanitizeLiveInputText("\u0000")).toBeNull();
    expect(resolveRemoteBrowserAddressInput("example.com/login")).toEqual({ ok: true, url: "https://example.com/login" });
    expect(resolveRemoteBrowserAddressInput("localhost:3000/app")).toEqual({ ok: true, url: "http://localhost:3000/app" });
    expect(resolveRemoteBrowserAddressInput("[::1]:5173")).toEqual({ ok: true, url: "http://[::1]:5173/" });
    expect(resolveRemoteBrowserAddressInput("how to center a div")).toEqual({
      ok: true,
      url: "https://duckduckgo.com/?q=how%20to%20center%20a%20div",
    });
    expect(resolveRemoteBrowserAddressInput("javascript:alert(1)")).toEqual({ ok: false });
    expect(resolveRemoteBrowserAddressInput("file:///etc/passwd")).toEqual({ ok: false });
    expect(resolveRemoteBrowserAddressInput("data:text/html,hi")).toEqual({ ok: false });
    expect(resolveRemoteBrowserAddressInput("   ")).toEqual({ ok: false });
    expect(siteLabelForUrl("https://www.github.com/goat-si/goat")).toBe("github.com");
    expect(siteLabelForUrl("http://127.0.0.1:3000/app")).toBe("localhost");
  });
});

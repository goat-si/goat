import { afterEach, describe, expect, it, vi } from "vitest";
import {
  applyTerminalAttachStreamEvent,
  INITIAL_TERMINAL_OUTPUT_CURSOR,
  nextTerminalAttachSeedState,
} from "~/runtime-overrides/client-runtime/state/terminal.ts";
import { synchronizeTerminalSession } from "../../components/ThreadTerminalDrawer";

import { GhosttyTerminalCore } from "./core";
import {
  advanceTerminalSelectionClickSequence,
  applyTerminalCopyEvent,
  clearPrimedTerminalCopyInput,
  isTerminalCompositionKey,
  isTerminalCopyShortcut,
  primeTerminalCopyInput,
  resolveTerminalMouseData,
  terminalContentOriginY,
  terminalSelectionAutoscrollRows,
  terminalWheelDeltaRows,
  GhosttyTerminalSurface,
  type GhosttyTerminalSurfaceOptions,
} from "./surface";
import { orderTerminalInput } from "../../state/terminalInputOrder";

vi.mock("./vendor/ghostty-vt.wasm?url", async () => ({
  default: (await import("./vendor/ghostty-vt.wasm?inline")).default,
}));
vi.mock("./vendor/ghostty-write-pty.wasm?url&no-inline", async () => ({
  default: (await import("./vendor/ghostty-write-pty.wasm?inline")).default,
}));

describe("GhosttyTerminalSurface visibility", () => {
  const surfaces = new Set<GhosttyTerminalSurface>();

  function key(
    surface: GhosttyTerminalSurface,
    key: string,
    code: string,
    modifiers: Partial<
      Pick<
        KeyboardEvent,
        | "altKey"
        | "ctrlKey"
        | "metaKey"
        | "shiftKey"
        | "isComposing"
        | "repeat"
        | "keyCode"
        | "getModifierState"
      >
    > = {},
    type = "keydown",
    target: EventTarget = surface.input,
  ) {
    const event = Object.assign(new Event(type, { cancelable: true }), {
      key,
      code,
      altKey: false,
      ctrlKey: false,
      metaKey: false,
      shiftKey: false,
      isComposing: false,
      repeat: false,
      keyCode: 0,
      getModifierState: () => false,
      ...modifiers,
    });
    target.dispatchEvent(event);
    return event;
  }

  function createHarness() {
    vi.useFakeTimers();
    const frames = new Map<number, FrameRequestCallback>();
    const resizeTargets = new Map<(entries: { target: Element }[]) => void, Set<Element>>();
    const paint = vi.fn((_operation: string, _args: ReadonlyArray<unknown>) => {});
    let frameId = 0;
    const requestFrame = vi.fn((callback: FrameRequestCallback) => {
      frames.set(++frameId, callback);
      return frameId;
    });

    class TerminalTestElement extends EventTarget {
      style: Record<string, string> = {};
      parentElement: TerminalTestElement | null = null;
      clientWidth = 168;
      clientHeight = 104;
      width = 300;
      height = 150;
      value = "";
      children: TerminalTestElement[] = [];
      private readonly captures = new Set<number>();

      setAttribute() {}
      append(...children: TerminalTestElement[]) {
        for (const child of children) child.parentElement = this;
      }
      replaceChildren(...children: TerminalTestElement[]) {
        this.children = children;
        this.append(...children);
      }
      remove() {
        this.parentElement = null;
      }
      getContext() {
        return context;
      }
      focus() {
        fakeDocument.activeElement = this;
        this.dispatchEvent(new Event("focus"));
      }
      setPointerCapture(pointerId: number) {
        this.captures.add(pointerId);
      }
      hasPointerCapture(pointerId: number) {
        return this.captures.has(pointerId);
      }
      releasePointerCapture(pointerId: number) {
        this.captures.delete(pointerId);
      }
      getBoundingClientRect() {
        return { left: 0, top: 0, right: 168, bottom: 104, width: 168, height: 104 };
      }
    }

    const canvas = new TerminalTestElement();
    const mount = new TerminalTestElement();
    const context = {
      canvas,
      beginPath() {},
      clip() {},
      getTransform: () => ({ a: 1, d: 1 }),
      rect() {},
      resetTransform() {},
      restore() {},
      save() {},
      setTransform() {},
      fillRect: (...args: number[]) => paint("fillRect", args),
      strokeRect: (...args: number[]) => paint("strokeRect", args),
      fillText: (...args: [string, number, number, number?]) => paint("fillText", args),
      measureText: (text: string) => ({
        width: text.length * 8,
        actualBoundingBoxAscent: 9,
        actualBoundingBoxDescent: 3,
      }),
    };
    const fakeDocument = {
      activeElement: null as TerminalTestElement | null,
      createElement: (tag: string) => (tag === "canvas" ? canvas : new TerminalTestElement()),
      fonts: Object.assign(new EventTarget(), { load: async () => [], add() {} }),
    };
    vi.stubGlobal("document", fakeDocument);
    vi.stubGlobal(
      "window",
      Object.assign(new EventTarget(), {
        devicePixelRatio: 1,
        innerHeight: 104,
        requestAnimationFrame: requestFrame,
        cancelAnimationFrame: (id: number) => frames.delete(id),
        setTimeout,
        clearTimeout,
        setInterval,
        clearInterval,
        matchMedia: () => Object.assign(new EventTarget(), { matches: false }),
      }),
    );
    // Paste chunks yield through a message task; deliver it on the fake clock.
    vi.stubGlobal(
      "MessageChannel",
      class {
        readonly port1 = { onmessage: null as (() => void) | null, close() {} };
        readonly port2 = { postMessage: () => setTimeout(() => this.port1.onmessage?.(), 0) };
      },
    );
    vi.stubGlobal(
      "ResizeObserver",
      class {
        private readonly callback: (entries: { target: Element }[]) => void;

        constructor(callback: (entries: { target: Element }[]) => void) {
          this.callback = callback;
          resizeTargets.set(callback, new Set());
        }
        observe(target: Element) {
          resizeTargets.get(this.callback)?.add(target);
        }
        unobserve(target: Element) {
          resizeTargets.get(this.callback)?.delete(target);
        }
        disconnect() {
          resizeTargets.delete(this.callback);
        }
      },
    );
    const snapshot = vi.spyOn(GhosttyTerminalCore.prototype, "snapshot");
    const onData = vi.fn<(data: string) => void>();

    return {
      canvas,
      mount,
      frames,
      paint,
      requestFrame,
      snapshot,
      onData,
      get renderedSnapshot() {
        const result = snapshot.mock.results.at(-1);
        if (result?.type !== "return") throw new Error("No terminal snapshot was rendered");
        return result.value;
      },
      flushFrame() {
        const queued = [...frames.values()];
        frames.clear();
        for (const callback of queued) callback(0);
      },
      resize() {
        for (const [callback, targets] of resizeTargets) {
          callback([...targets].map((target) => ({ target })));
        }
      },
      pointer(
        type: string,
        clientX: number,
        buttons: number,
        modifiers: boolean | Partial<Pick<MouseEvent, "ctrlKey" | "metaKey" | "shiftKey">> = {},
        button = 0,
        clientY = 5,
      ) {
        canvas.dispatchEvent(
          Object.assign(new Event(type, { cancelable: true }), {
            clientX,
            clientY,
            pointerId: 1,
            button,
            buttons,
            ...(typeof modifiers === "boolean" ? { shiftKey: modifiers } : modifiers),
          }),
        );
      },
      touch(type: string, clientY: number, pointerId = 2) {
        canvas.dispatchEvent(
          Object.assign(new Event(type, { cancelable: true }), {
            clientX: 40,
            clientY,
            pointerId,
            pointerType: "touch",
            isPrimary: pointerId === 2,
            button: 0,
            buttons: type === "pointerup" ? 0 : 1,
            shiftKey: false,
          }),
        );
      },
      async create(options: Partial<GhosttyTerminalSurfaceOptions> = {}) {
        const surface = await GhosttyTerminalSurface.create(mount as unknown as HTMLElement, {
          theme: {
            foreground: { r: 255, g: 255, b: 255 },
            background: { r: 0, g: 0, b: 0 },
            cursor: { r: 255, g: 255, b: 255 },
          },
          onData,
          onResize() {},
          onSelectionChange() {},
          beforeKey: () => false,
          onLinkActivate() {},
          ...options,
          get visible() {
            return options.visible ?? true;
          },
        });
        surfaces.add(surface);
        return surface;
      },
    };
  }

  afterEach(() => {
    for (const surface of surfaces) surface.dispose();
    surfaces.clear();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("preserves shell Ctrl+A and ordinary application navigation", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    key(surface, "a", "KeyA", { ctrlKey: true });
    key(surface, "PageUp", "PageUp");
    key(surface, "PageDown", "PageDown");
    key(surface, "Home", "Home");
    key(surface, "End", "End");
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual([
      "\x01",
      "\x1b[5~",
      "\x1b[6~",
      "\x1b[H",
      "\x1b[F",
    ]);
    expect(surface.hasSelection()).toBe(false);
  });

  it("sends nothing for Ctrl+Shift+C or Ctrl+Insert without a selection but keeps Ctrl+C", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    key(surface, "C", "KeyC", { ctrlKey: true, shiftKey: true });
    key(surface, "Insert", "Insert", { ctrlKey: true });
    expect(harness.onData).not.toHaveBeenCalled();
    key(surface, "c", "KeyC", { ctrlKey: true });
    key(surface, "Insert", "Insert", { ctrlKey: true, altKey: true });
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["\x03", "\x1b[2;7~"]);
  });

  it("sends nothing for Cmd+C on macOS without a selection", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    key(surface, "c", "KeyC", { metaKey: true });
    expect(harness.onData).not.toHaveBeenCalled();
  });

  it("skips middle-click selection paste when the desktop turned primary paste off", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const surface = await harness.create();
    surface.write("echo hi");
    surface.selectAll();
    const pasteFromClipboard = vi.spyOn(surface, "pasteFromClipboard");

    let primaryPasteEnabled = false;
    Object.assign(window, { desktopBridge: { getPrimaryPasteEnabled: () => primaryPasteEnabled } });
    harness.pointer("pointerdown", 5, 4, {}, 1);
    expect(pasteFromClipboard).not.toHaveBeenCalled();

    primaryPasteEnabled = true;
    harness.pointer("pointerdown", 5, 4, {}, 1);
    expect(pasteFromClipboard).toHaveBeenCalledOnce();
  });

  it("copies on Ctrl+Shift+C when a non-Latin layout reports another letter on KeyC", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    Object.assign(surface.input, { select() {} });
    const execCommand = vi.fn(() => true);
    Object.assign(document, { execCommand });
    surface.write("SELECTED_OUTPUT");
    surface.selectAll();
    // Russian layout: Cyrillic Es (U+0421) on the physical C key.
    key(surface, "С", "KeyC", { ctrlKey: true, shiftKey: true });
    expect(execCommand).toHaveBeenCalledWith("copy");
    expect(harness.onData).not.toHaveBeenCalled();
  });

  it("leaves modified history keys with alternate-screen applications", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    surface.write("\x1b[?1049happ");
    key(surface, "PageUp", "PageUp", { shiftKey: true });
    key(surface, "End", "End", { ctrlKey: true, shiftKey: true });
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["\x1b[5;2~", "\x1b[1;6F"]);
    surface.selectAll();
    expect(surface.getSelection()).toBe("app");
    surface.write("\x1b[?1049l");
    expect(surface.getSelection()).toBe("");
  });

  it("suppresses local shortcut releases in Kitty sessions, including read-only observers", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    surface.input.readOnly = true;
    surface.write("history\x1b[>31u");
    for (const [name, code, modifiers] of [
      ["PageUp", "PageUp", { shiftKey: true }],
      ["Home", "Home", { ctrlKey: true, shiftKey: true }],
      ["a", "KeyA", { ctrlKey: true, shiftKey: true }],
    ] as const) {
      key(surface, name, code, modifiers);
      key(surface, name, code, modifiers, "keyup");
    }
    expect(surface.getSelection()).toBe("history");
    expect(harness.onData).not.toHaveBeenCalled();

    key(surface, "PageUp", "PageUp");
    key(surface, "PageUp", "PageUp", {}, "keyup");
    expect(harness.onData).toHaveBeenCalledTimes(2);
    expect(harness.onData.mock.calls[1]?.[0]).toContain(":3");
  });

  it("reports Kitty releases only for presses encoded by this surface", async () => {
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    surface.write("\x1b[>11u");

    key(surface, "a", "KeyA");
    key(surface, "a", "KeyA", {}, "keyup");
    key(surface, "Control", "ControlLeft", { ctrlKey: true });
    // App capture stops Ctrl+D before it reaches the terminal input.
    key(surface, "d", "KeyD", { ctrlKey: true }, "keydown", window);
    key(surface, "d", "KeyD", { ctrlKey: true }, "keyup");
    key(surface, "Control", "ControlLeft", {}, "keyup");

    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual([
      "\x1b[97u",
      "\x1b[97;1:3u",
      "\x1b[57442;5u",
      "\x1b[57442;1:3u",
    ]);
  });

  it("keeps a held Kitty press through focus changes and an app-consumed repeat", async () => {
    const harness = createHarness();
    let consumeRepeat = false;
    const surface = await harness.create({ beforeKey: () => !consumeRepeat });
    surface.write("\x1b[>11u");

    key(surface, "a", "KeyA");
    key(surface, "a", "KeyA", { repeat: true });
    surface.input.dispatchEvent(new Event("blur"));
    window.dispatchEvent(new Event("blur"));
    window.dispatchEvent(new Event("focus"));
    surface.input.dispatchEvent(new Event("focus"));
    consumeRepeat = true;
    key(surface, "a", "KeyA", { repeat: true });
    key(surface, "a", "KeyA", {}, "keyup");

    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual([
      "\x1b[97u",
      "\x1b[97;1:2u",
      "\x1b[97;1:3u",
    ]);
  });

  it("reports focus transitions only while DEC 1004 is enabled", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const surface = await harness.create();
    const blur = () => surface.input.dispatchEvent(new Event("blur"));
    const reports = () => harness.onData.mock.calls.map(([data]) => data);

    surface.write("\x1b[?1004h");
    surface.focus();
    surface.focus();
    blur();
    blur();
    expect(reports()).toEqual(["\x1b[I", "\x1b[O"]);

    harness.onData.mockClear();
    surface.write("\x1b[?1004l");
    surface.focus();
    blur();
    expect(reports()).toEqual([]);
  });

  it("reports the blur of an input focused while the surface was still loading", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const pending = harness.create();
    harness.mount.children[1]?.focus();
    const surface = await pending;

    surface.write("\x1b[?1004h");
    surface.input.dispatchEvent(new Event("blur"));
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["\x1b[O"]);
  });

  it("honors host interception, IME candidates, and AltGr before local shortcuts", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    let allow = false;
    const surface = await harness.create({ beforeKey: () => allow });
    surface.write("hello\x1b[>31u");
    key(surface, "a", "KeyA", { ctrlKey: true, shiftKey: true });
    key(surface, "a", "KeyA", {}, "keyup");
    expect(surface.hasSelection()).toBe(false);
    allow = true;
    surface.input.value = "候補";
    key(surface, "a", "KeyA", { ctrlKey: true, shiftKey: true, isComposing: true });
    key(surface, "a", "KeyA", {}, "keyup");
    key(surface, "a", "KeyA", { ctrlKey: true, shiftKey: true, keyCode: 229 });
    key(surface, "a", "KeyA", {}, "keyup");
    key(surface, "a", "KeyA", {
      ctrlKey: true,
      shiftKey: true,
      altKey: true,
      getModifierState: (modifier) => modifier === "AltGraph",
    });
    key(surface, "a", "KeyA", {}, "keyup");
    expect(surface.input.value).toBe("候補");
    expect(surface.hasSelection()).toBe(false);
    expect(harness.onData).not.toHaveBeenCalled();
  });

  function compose(surface: GhosttyTerminalSurface, type: string, data: string) {
    surface.input.dispatchEvent(Object.assign(new Event(type), { data }));
  }

  it("shows a Korean IME composition at the cursor until it commits, then sends it once", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create();
    surface.write("$ ");
    harness.flushFrame();
    const preedit = surface.preedit;
    expect(preedit.hidden).toBe(true);

    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "ㅎ");
    expect(preedit.hidden).toBe(false);
    expect(preedit.textContent).toBe("ㅎ");
    compose(surface, "compositionupdate", "하");
    compose(surface, "compositionupdate", "한");
    expect(preedit.textContent).toBe("한");
    // The composition sits on the cursor cell in the terminal's own font and colors.
    expect(preedit.style.left).toBe(surface.input.style.left);
    expect(preedit.style.top).toBe(surface.input.style.top);
    expect(preedit.style.font).toContain("px");
    expect(preedit.style.color).toBe("rgb(255, 255, 255)");
    expect(preedit.style.backgroundColor).toBe("rgb(0, 0, 0)");
    expect(harness.onData).not.toHaveBeenCalled();

    surface.input.value = "한";
    compose(surface, "compositionend", "한");
    expect(preedit.hidden).toBe(true);
    expect(preedit.textContent).toBe("");
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["한"]);
  });

  it("hides an abandoned composition when the input loses focus or the surface is disposed", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create();
    harness.flushFrame();
    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "に");
    expect(surface.preedit.hidden).toBe(false);
    surface.input.dispatchEvent(new Event("blur"));
    expect(surface.preedit.hidden).toBe(true);

    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "に");
    const preedit = surface.preedit;
    surface.dispose();
    expect(preedit.parentElement).toBeNull();
    expect(harness.onData).not.toHaveBeenCalled();
  });

  it("ends an abandoned composition on blur so keys after refocus reach the terminal", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "ㅎ");
    surface.input.value = "ㅎ";
    // Focus leaves mid-syllable and the IME never sends compositionend.
    surface.input.dispatchEvent(new Event("blur"));
    expect(surface.input.value).toBe("");
    surface.input.dispatchEvent(new Event("focus"));
    key(surface, "c", "KeyC", { ctrlKey: true });
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["\x03"]);
  });


  // Perf-R6c: predictive local echo for a terminal whose echo is slow (another machine).
  function typeChar(surface: GhosttyTerminalSurface, char: string) {
    surface.input.value = char;
    surface.input.dispatchEvent(Object.assign(new Event("input"), { data: char, inputType: "insertText", isComposing: false }));
  }

  async function slowEchoSurface() {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true, predictiveEcho: true });
    surface.write("$ ");
    harness.flushFrame();
    // The first key of a line is never drawn ahead: its echo, 150 ms later, measures the round trip and confirms it.
    typeChar(surface, "l");
    expect(surface.prediction?.hidden).toBe(true);
    vi.advanceTimersByTime(150);
    surface.write("l");
    return { harness, surface, prediction: surface.prediction! };
  }

  it("draws a slow echo at the cursor before it returns and drops it once echoed", async () => {
    const { harness, surface, prediction } = await slowEchoSurface();
    typeChar(surface, "s");
    expect(prediction.hidden).toBe(false);
    expect(prediction.textContent).toBe("s");
    expect(prediction.style.left).toBe(surface.input.style.left);
    expect(prediction.style.top).toBe(surface.input.style.top);
    vi.advanceTimersByTime(150);
    surface.write("s");
    expect(prediction.hidden).toBe(true);
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["l", "s"]);
  });

  it("never draws a predicted echo while an IME composes, nor for its commit or the keys after it", async () => {
    const { harness, surface, prediction } = await slowEchoSurface();
    typeChar(surface, "x");
    expect(prediction.textContent).toBe("x");
    compose(surface, "compositionstart", "");
    expect(prediction.hidden).toBe(true);
    compose(surface, "compositionupdate", "ㅎ");
    surface.input.dispatchEvent(Object.assign(new Event("input"), { data: "ㅎ", isComposing: true }));
    expect(surface.preedit.hidden).toBe(false);
    expect(prediction.hidden).toBe(true);
    vi.advanceTimersByTime(150);
    surface.write("x");
    expect(prediction.hidden).toBe(true);
    surface.input.value = "한";
    compose(surface, "compositionend", "한");
    expect(prediction.hidden).toBe(true);
    // The commit starts a new line of trust: the next key waits for its own echo.
    typeChar(surface, "y");
    expect(prediction.hidden).toBe(true);
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["l", "x", "한", "y"]);
  });

  it("never draws what a line that does not echo receives (a password), even after its echo is overdue", async () => {
    const { surface, prediction } = await slowEchoSurface();
    key(surface, "Enter", "Enter");
    surface.write("\r\nPassword: ");
    for (const char of "hunter2") {
      typeChar(surface, char);
      expect(prediction.hidden).toBe(true);
      vi.advanceTimersByTime(50);
    }
    vi.advanceTimersByTime(2_000);
    expect(prediction.hidden).toBe(true);
    expect(prediction.textContent ?? "").toBe("");
  });

  it("predicts nothing for a fast echo, on the alternate screen, or without the option", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const local = await harness.create({ beforeKey: () => true, predictiveEcho: true });
    for (const char of "ls -la") {
      typeChar(local, char);
      vi.advanceTimersByTime(5);
      local.write(char);
    }
    typeChar(local, "x");
    expect(local.prediction?.hidden).toBe(true);
    local.dispose();

    const { surface, prediction } = await slowEchoSurface();
    surface.write("\x1b[?1049h");
    typeChar(surface, "j");
    vi.advanceTimersByTime(150);
    surface.write("j");
    typeChar(surface, "k");
    expect(prediction.hidden).toBe(true);

    const plain = await createHarness().create({ beforeKey: () => true });
    expect(plain.prediction).toBeNull();
  });


  it("ends the predicted echo on a paste, an encoded write and an ASCII composition commit", async () => {
    const { surface, prediction } = await slowEchoSurface();
    typeChar(surface, "x");
    expect(prediction.textContent).toBe("x");
    paste(surface, "y\n");
    expect(prediction.hidden).toBe(true);
    typeChar(surface, "z");
    expect(prediction.hidden).toBe(true);
    vi.advanceTimersByTime(150);
    surface.write("xy\r\nz");
    // Trusted again only after a key's own echo; an encoded write (a chat code block) ends it once more.
    typeChar(surface, "a");
    vi.advanceTimersByTime(150);
    surface.write("a");
    typeChar(surface, "b");
    expect(prediction.textContent).toBe("b");
    expect(surface.sendEncodedInput("echo hi\r")).toBe(true);
    expect(prediction.hidden).toBe(true);
    typeChar(surface, "c");
    expect(prediction.hidden).toBe(true);
    vi.advanceTimersByTime(150);
    surface.write("c");
    // An IME in alphanumeric mode can commit plain ASCII: still never predicted, and it ends the line of trust.
    compose(surface, "compositionstart", "");
    surface.input.value = "q";
    compose(surface, "compositionend", "q");
    expect(prediction.hidden).toBe(true);
    typeChar(surface, "r");
    expect(prediction.hidden).toBe(true);
  });
  function paste(surface: GhosttyTerminalSurface, text: string) {
    surface.input.dispatchEvent(
      Object.assign(new Event("paste", { cancelable: true }), {
        clipboardData: { getData: () => text },
      }),
    );
  }

  it.each([true, false])("yields while encoding a large paste (bracketed: %s)", async (bracketed) => {
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    surface.write(bracketed ? "\x1b[?2004h" : "\x1b[?2004l");
    const head = "x".repeat(128 * 1024 - 1);
    const text = head + "😀\ufeff\r\n\x1b[201~\0\x7f";
    const encode = vi.spyOn(GhosttyTerminalCore.prototype, "encodePaste");

    paste(surface, text);
    expect(harness.onData.mock.calls.length).toBe(0);
    expect(encode.mock.calls.length).toBe(0);
    await vi.advanceTimersByTimeAsync(0);
    expect(encode).toHaveBeenCalledTimes(1);
    expect(encode.mock.calls[0]![0]).toBe(head);
    key(surface, "z", "KeyZ");
    surface.write(bracketed ? "\x1b[?2004l" : "\x1b[?2004h");
    const next = surface.pasteFromClipboard(async () => "next\n");
    expect(harness.onData).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(20);
    await next;
    const body = head + `😀\ufeff${bracketed ? "\r\n" : "\r\r"} [201~  `;
    expect(harness.onData.mock.calls.flat()).toEqual([
      bracketed ? `\x1b[200~${body}\x1b[201~` : body,
      "z",
      bracketed ? "next\r" : "\x1b[200~next\n\x1b[201~",
    ]);
  });

  it("orders a shortcut the drawer writes from beforeKey behind a large paste", async () => {
    const harness = createHarness();
    const surface = await harness.create({
      beforeKey: (event) => {
        if (event.key !== "l" || !event.ctrlKey) return true;
        // ThreadTerminalDrawer writes Ctrl+L through the terminal write command, which uses this order.
        void orderTerminalInput(() => harness.onData(""));
        return false;
      },
    });
    const text = "x".repeat(256 * 1024);

    paste(surface, text);
    key(surface, "l", "KeyL", { ctrlKey: true });
    key(surface, "z", "KeyZ");
    expect(harness.onData).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(20);
    expect(harness.onData.mock.calls.flat()).toEqual([text, "", "z"]);

    // With nothing pending, the shortcut is written synchronously, as in v1.
    key(surface, "l", "KeyL", { ctrlKey: true });
    expect(harness.onData).toHaveBeenLastCalledWith("");
  });

  it("sizes paste chunks by UTF-8 bytes", async () => {
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    const encode = vi.spyOn(GhosttyTerminalCore.prototype, "encodePaste");
    const text = "한".repeat(64 * 1024);

    paste(surface, text);
    await vi.advanceTimersByTimeAsync(20);
    const chunks = encode.mock.calls.map(([chunk]) => chunk);
    expect(chunks.join("")).toBe(text);
    expect(Math.max(...chunks.map((chunk) => new TextEncoder().encode(chunk).length))).toBeLessThanOrEqual(128 * 1024);
    expect(harness.onData.mock.calls.flat()).toEqual([text]);
  });

  it("reports a failed queued write as an uncaught error", async () => {
    const harness = createHarness();
    const report = vi.fn();
    vi.stubGlobal("reportError", report);
    const surface = await harness.create({ beforeKey: () => true });
    const failure = new Error("write failed");
    harness.onData.mockImplementation((data) => {
      if (data === "z") throw failure;
    });

    paste(surface, "x".repeat(256 * 1024));
    key(surface, "z", "KeyZ");
    await vi.advanceTimersByTimeAsync(20);
    expect(report).toHaveBeenCalledWith(failure);
  });

  it("cancels an in-progress paste and subsequent input on dispose", async () => {
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    const encode = vi.spyOn(GhosttyTerminalCore.prototype, "encodePaste");
    const pendingPaste = surface.pasteFromClipboard(async () => "x".repeat(256 * 1024));
    await vi.advanceTimersByTimeAsync(0);
    expect(encode).toHaveBeenCalledTimes(1);
    key(surface, "z", "KeyZ");
    expect(harness.onData).not.toHaveBeenCalled();

    surface.dispose();
    await vi.advanceTimersByTimeAsync(20);
    await pendingPaste;
    expect(encode).toHaveBeenCalledTimes(1);
    expect(harness.onData).not.toHaveBeenCalled();
  });

  it("drops input queued behind a paste once input is blocked before it dispatches (GOAT 2 MUX-3 reconnecting)", async () => {
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    paste(surface, "x".repeat(256 * 1024));
    key(surface, "z", "KeyZ");
    expect(surface.sendEncodedInput("queued")).toBe(true);
    surface.setInputBlocked(true);
    await vi.advanceTimersByTimeAsync(20);
    expect(harness.onData).not.toHaveBeenCalled();
    expect(surface.sendEncodedInput("later")).toBe(false);
  });

  it("refuses a queued bracketed code paste when the program turned bracketed paste off before it dispatched (GOAT 2 MUX-3)", async () => {
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    const mode = vi.spyOn(GhosttyTerminalCore.prototype, "isBracketedPaste").mockReturnValue(true);
    paste(surface, "x".repeat(256 * 1024));
    expect(surface.sendEncodedInput("\x1b[200~a\nb\x1b[201~", true)).toBe(true);
    mode.mockReturnValue(false);
    await vi.advanceTimersByTimeAsync(20);
    expect(harness.onData.mock.calls.flat().some((data) => String(data).includes("a\nb"))).toBe(false);
    expect(surface.sendEncodedInput("\x1b[200~c\x1b[201~", true)).toBe(false);
  });

  it.each(["native", "clipboard"])("pastes once when %s arrives first", async (first) => {
    const harness = createHarness();
    const read = Promise.resolve("echo hi");
    vi.stubGlobal("navigator", {
      platform: "MacIntel",
      clipboard: { readText: () => read },
    });
    const surface = await harness.create({ beforeKey: () => true });

    key(surface, "v", "KeyV", { metaKey: true });
    if (first === "native") paste(surface, "echo hi");
    await read;
    if (first === "clipboard") paste(surface, "echo hi");

    expect(harness.onData.mock.calls).toEqual([["echo hi"]]);
  });

  it.each(["V keyup", "blur", "Meta keyup without V keyup"])(
    "accepts a later identical menu paste after %s",
    async (end) => {
      const harness = createHarness();
      const read = Promise.resolve("echo hi");
      vi.stubGlobal("navigator", {
        platform: "MacIntel",
        clipboard: { readText: () => read },
      });
      const surface = await harness.create({ beforeKey: () => true });

      key(surface, "v", "KeyV", { metaKey: true });
      await read;
      expect(harness.onData.mock.calls).toEqual([["echo hi"]]);
      if (end === "blur") surface.input.dispatchEvent(new Event("blur"));
      else if (end === "V keyup") key(surface, "v", "KeyV", { metaKey: true }, "keyup");
      // macOS can omit V keyup while Command is held.
      else key(surface, "Meta", "MetaLeft", {}, "keyup");
      paste(surface, "echo hi");

      expect(harness.onData.mock.calls).toEqual([["echo hi"], ["echo hi"]]);
    },
  );

  it("keeps a selection through redraws until the selected text changes", async () => {
    const harness = createHarness();
    const surface = await harness.create();
    const seed = nextTerminalAttachSeedState();
    let state = applyTerminalAttachStreamEvent(seed, {
      type: "snapshot",
      snapshot: {
        threadId: "thread",
        terminalId: "term-1",
        cwd: "/repo",
        worktreePath: null,
        status: "running",
        pid: 123,
        history: "* Working |",
        exitCode: null,
        exitSignal: null,
        label: "Terminal",
        updatedAt: "2026-10-20T00:00:00.000Z",
      },
    });
    let cursor = synchronizeTerminalSession(surface, seed, state, INITIAL_TERMINAL_OUTPUT_CURSOR);
    harness.flushFrame();
    harness.pointer("pointerdown", 5, 1);
    harness.pointer("pointermove", 85, 1);
    harness.pointer("pointerup", 85, 0);
    expect(surface.getSelection()).toBe("* Working |");

    // A TUI repaints its spinner line in place, the way Claude Code redraws.
    const redraw = (data: string) => {
      const previous = state;
      state = applyTerminalAttachStreamEvent(state, {
        type: "output",
        threadId: "thread",
        terminalId: "term-1",
        data,
      });
      cursor = synchronizeTerminalSession(surface, previous, state, cursor);
    };
    redraw("\r\x1b[2K* Working |");
    expect(surface.getSelection()).toBe("* Working |");

    redraw("\r\x1b[2K* Working /");
    expect(surface.getSelection()).toBe("");
    expect(surface.getSelectionPosition()).toBeNull();
  });

  it("keeps a multiline selection when Control-click opens the context menu on macOS", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    let selectionAtContextMenu: string | null = null;
    const surface = await harness.create({
      onContextMenu: () => {
        selectionAtContextMenu = surface.getSelection();
      },
    });
    surface.write("alpha\r\nbravo\r\ncharlie");
    harness.flushFrame();
    harness.pointer("pointerdown", 1, 1, {}, 0, 1);
    harness.pointer("pointermove", 55, 1, {}, 0, 30);
    harness.pointer("pointerup", 55, 0, {}, 0, 30);
    const selected = surface.getSelection();
    expect(selected.split("\n").length).toBeGreaterThan(1);

    // macOS Chromium reports Control-click as a primary press, then fires contextmenu on press.
    harness.pointer("pointerdown", 9, 1, { ctrlKey: true }, 0, 1);
    harness.canvas.dispatchEvent(
      Object.assign(new Event("contextmenu", { cancelable: true }), {
        clientX: 9,
        clientY: 1,
        button: 0,
        buttons: 1,
        ctrlKey: true,
      }),
    );

    expect(selectionAtContextMenu).toBe(selected);
  });

  it("reports where a selection sits after output scrolls it", async () => {
    const harness = createHarness();
    const surface = await harness.create();
    const rows = Array.from({ length: 10 }, (_, index) => `row ${index}`);
    surface.write(`\x1b[?1049h\x1b[H${rows.join("\r\n")}`);
    harness.flushFrame();
    harness.pointer("pointerdown", 5, 1, {}, 0, 50);
    harness.pointer("pointermove", 45, 1, {}, 0, 50);
    harness.pointer("pointerup", 45, 0, {}, 0, 50);
    const text = surface.getSelection();
    const before = surface.getSelectionPosition();
    expect(text).toMatch(/^row \d$/);

    surface.write("\r\nrow 10\r\nrow 11");
    expect(surface.getSelection()).toBe(text);
    expect(surface.getSelectionPosition()?.start.y).toBe(before!.start.y - 2);
  });

  it("keeps a drag anchored to its text when output scrolls it mid-drag", async () => {
    const harness = createHarness();
    const surface = await harness.create();
    const rows = Array.from({ length: 10 }, (_, index) => `row ${index}`);
    surface.write(`\x1b[?1049h\x1b[H${rows.join("\r\n")}`);
    harness.flushFrame();
    harness.pointer("pointerdown", 5, 1, {}, 0, 50);
    harness.pointer("pointermove", 45, 1, {}, 0, 50);
    expect(surface.getSelection()).toBe("row 6");

    // The pointer stays over the row that output scrolls "row 8" into.
    surface.write("\r\nrow 10\r\nrow 11");
    harness.pointer("pointermove", 53, 1, {}, 0, 50);
    expect(surface.getSelection()).toBe("row 6\nrow 7\nrow 8");
  });

  it("does not activate a link replaced before pointer release", async () => {
    const harness = createHarness();
    const onLinkActivate = vi.fn();
    const surface = await harness.create({ onLinkActivate });
    surface.write("https://first.example");
    harness.flushFrame();

    harness.pointer("pointerdown", 5, 1);
    surface.write("\x1b[2J\x1b[Hhttps://second.example");
    harness.flushFrame();
    harness.pointer("pointerup", 5, 0);

    expect(onLinkActivate).not.toHaveBeenCalled();
  });

  it.each([
    { scenario: "missing", exists: false },
    { scenario: "file", exists: true },
    { scenario: "replaced", exists: true },
    { scenario: "superseded", exists: false },
    { scenario: "hidden", exists: false },
    { scenario: "dragged", exists: true },
    { scenario: "keyboard-selected", exists: false },
    { scenario: "selection-cleared", exists: true },
    { scenario: "output-cleaned", exists: true },
  ])(
    "validates a quick click without waiting for hover: $scenario",
    async ({ scenario, exists }) => {
      vi.stubGlobal("navigator", { platform: "Linux x86_64" });
      const harness = createHarness();
      let resolveValidation!: (exists: boolean) => void;
      const validation = new Promise<boolean>((resolve) => {
        resolveValidation = resolve;
      });
      const validateLink = vi.fn(() => validation);
      const onLinkActivate = vi.fn();
      const surface = await harness.create({
        beforeKey: () => true,
        canActivateLink: () => false,
        validateLink,
        onLinkActivate,
      });
      surface.write("src/main.ts");
      harness.flushFrame();
      surface.selectAll();
      expect(surface.getSelection()).toBe("src/main.ts");
      harness.pointer("pointerdown", 5, 1);
      expect(validateLink).toHaveBeenCalledWith("src/main.ts");
      if (scenario === "dragged") harness.pointer("pointermove", 45, 1);
      harness.pointer("pointerup", 5, 0);
      expect(onLinkActivate).not.toHaveBeenCalled();
      if (scenario === "replaced") {
        surface.write("\r\x1b[2Ksrc/other.ts");
        harness.flushFrame();
      }
      if (scenario === "superseded") harness.pointer("pointerdown", 5, 1);
      if (scenario === "hidden") {
        surface.setVisible(false);
        surface.setVisible(true);
      }
      if (scenario === "keyboard-selected")
        key(surface, "a", "KeyA", { ctrlKey: true, shiftKey: true });
      if (scenario === "selection-cleared") surface.clearSelection();
      if (scenario === "output-cleaned") surface.clearSelection({ source: "output" });
      resolveValidation(exists);
      await validation;
      expect(onLinkActivate).toHaveBeenCalledTimes(
        scenario === "file" || scenario === "output-cleaned" ? 1 : 0,
      );
      if (scenario === "missing" || scenario === "selection-cleared")
        expect(surface.getSelection()).toBe("");
      if (
        scenario === "file" ||
        scenario === "hidden" ||
        scenario === "superseded" ||
        scenario === "keyboard-selected"
      ) {
        expect(surface.getSelection()).not.toBe("");
      }
    },
  );

  it.each([
    { scenario: "the whole candidate exists", existing: "./a:1:22:DD", opened: "./a:1:22:DD" },
    { scenario: "only its location exists", existing: "./a:1:22", opened: "./a:1:22" },
    { scenario: "neither exists", existing: "", opened: null },
  ])("opens a path with text after its location when $scenario", async ({ existing, opened }) => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" });
    const harness = createHarness();
    const onLinkActivate = vi.fn();
    const onLinkHover = vi.fn();
    const validateLink = vi.fn(async (text: string) => text === existing);
    const surface = await harness.create({
      beforeKey: () => true,
      canActivateLink: () => false,
      validateLink,
      onLinkActivate,
      onLinkHover,
    });
    surface.write("./a:1:22:DD");
    harness.flushFrame();
    vi.advanceTimersByTime(250);
    harness.pointer("pointermove", 5, 0);
    expect(onLinkHover).toHaveBeenLastCalledWith("./a:1:22:DD", "./a:1:22");
    harness.pointer("pointerdown", 5, 1);
    harness.pointer("pointerup", 5, 0);
    await vi.waitFor(() =>
      expect(validateLink).toHaveBeenCalledTimes(existing === "./a:1:22:DD" ? 1 : 2),
    );
    await Promise.resolve();
    expect(onLinkActivate.mock.calls.map(([text]) => text)).toEqual(opened ? [opened] : []);
  });

  it("only requests validation for a stable visible link under the pointer", async () => {
    const harness = createHarness();
    const onLinkHover = vi.fn();
    const surface = await harness.create({ onLinkHover, canActivateLink: () => false });
    surface.write("\x1b[?1049h\x1b[Hsrc/first.ts");
    harness.flushFrame();
    vi.advanceTimersByTime(250);
    expect(onLinkHover).not.toHaveBeenCalled();

    harness.pointer("pointermove", 5, 0);
    expect(onLinkHover).toHaveBeenLastCalledWith("src/first.ts");
    onLinkHover.mockClear();
    for (let index = 0; index < 100; index++) {
      surface.write(`\r\x1b[2Ksrc/file-${index}.ts`);
      harness.flushFrame();
      vi.advanceTimersByTime(10);
    }
    vi.advanceTimersByTime(239);
    expect(onLinkHover.mock.calls.filter(([text]) => text !== null)).toEqual([]);
    vi.advanceTimersByTime(1);
    harness.flushFrame();
    vi.advanceTimersByTime(1_000);
    expect(onLinkHover.mock.calls.filter(([text]) => text !== null)).toEqual([["src/file-99.ts"]]);
    onLinkHover.mockClear();

    harness.pointer("pointerleave", 5, 0);
    surface.write("\r\x1b[2Ksrc/recent.ts");
    harness.flushFrame();
    vi.advanceTimersByTime(150);
    harness.pointer("pointermove", 5, 0);
    vi.advanceTimersByTime(99);
    expect(onLinkHover.mock.calls.filter(([text]) => text !== null)).toEqual([]);
    vi.advanceTimersByTime(1);
    expect(onLinkHover).toHaveBeenLastCalledWith("src/recent.ts");
    onLinkHover.mockClear();

    harness.pointer("pointerleave", 5, 0);
    surface.write("\r\x1b[2Ksrc/still.ts");
    harness.flushFrame();
    vi.advanceTimersByTime(250);
    surface.write("\x1b[2;1Hother output");
    harness.flushFrame();
    harness.pointer("pointermove", 5, 0);
    expect(onLinkHover).toHaveBeenLastCalledWith("src/still.ts");
    onLinkHover.mockClear();

    surface.write("\x1b[H\x1b[2Ksrc/move.ts");
    harness.flushFrame();
    harness.pointer("pointermove", 45, 0);
    vi.advanceTimersByTime(150);
    surface.write("\r\x1b[2K src/move.ts");
    harness.flushFrame();
    vi.advanceTimersByTime(249);
    expect(onLinkHover.mock.calls.filter(([text]) => text !== null)).toEqual([]);
    vi.advanceTimersByTime(1);
    expect(onLinkHover).toHaveBeenLastCalledWith("src/move.ts");
    onLinkHover.mockClear();

    for (const [index, cancel] of [
      () => {
        surface.write("\r\x1b[2Kplain text");
        harness.flushFrame();
      },
      () => harness.pointer("pointerleave", 5, 0),
      () => surface.setVisible(false),
      () => surface.dispose(),
    ].entries()) {
      surface.setVisible(true);
      surface.write(`\x1b[H\x1b[2Ksrc/next-${index}.ts`);
      harness.flushFrame();
      harness.pointer("pointermove", 5, 0);
      cancel();
      vi.advanceTimersByTime(250);
      expect(onLinkHover.mock.calls.filter(([text]) => text !== null)).toEqual([]);
    }
  });

  it.each([false, true])(
    "uses visibility %s if it changes while WASM initializes",
    async (visible) => {
      const harness = createHarness();
      let markCreated!: () => void;
      const created = new Promise<void>((resolve) => {
        markCreated = resolve;
      });
      let finishLoading!: () => void;
      const release = new Promise<void>((resolve) => {
        finishLoading = resolve;
      });
      const create = GhosttyTerminalCore.create;
      vi.spyOn(GhosttyTerminalCore, "create").mockImplementation(async (...args) => {
        const core = await create(...args);
        markCreated();
        await release;
        return core;
      });
      let currentVisible = !visible;
      const pending = harness.create({
        get visible() {
          return currentVisible;
        },
      });
      await created;
      currentVisible = visible;
      harness.paint.mockClear();
      finishLoading();
      const surface = await pending;

      expect(harness.snapshot).toHaveBeenCalledTimes(visible ? 1 : 0);
      if (!visible) expect(harness.paint).not.toHaveBeenCalled();
      surface.write("ready\x1b[5n");
      expect(harness.onData).toHaveBeenCalledWith("\x1b[0n");
      if (!visible) {
        expect(harness.frames.size).toBe(0);
        surface.setVisible(true);
      } else {
        harness.flushFrame();
      }
      expect(harness.renderedSnapshot.rowData[0]?.text).toContain("ready");
    },
  );
});

describe("isTerminalCopyShortcut", () => {
  const event = (overrides: Partial<Parameters<typeof isTerminalCopyShortcut>[0]> = {}) => ({
    altKey: false,
    code: "KeyC",
    ctrlKey: false,
    key: "c",
    metaKey: false,
    shiftKey: false,
    ...overrides,
  });

  it("keeps Ctrl+C available for SIGINT on macOS", () => {
    expect(isTerminalCopyShortcut(event({ ctrlKey: true }), "MacIntel")).toBe(false);
    expect(isTerminalCopyShortcut(event({ metaKey: true }), "MacIntel")).toBe(true);
  });

  it("uses the produced character instead of the physical key position", () => {
    expect(isTerminalCopyShortcut(event({ key: "C", metaKey: true }), "MacIntel")).toBe(true);
    expect(isTerminalCopyShortcut(event({ key: "j", metaKey: true }), "MacIntel")).toBe(false);
  });
});

describe("applyTerminalCopyEvent", () => {
  // regression: #7678 copying a terminal selection produced a blank clipboard
  it("leaves the writeText fallback alive when clipboardData is missing", () => {
    // Electron menu Copy often omits clipboardData.
    expect(applyTerminalCopyEvent("ls -la", null)).toEqual({
      preventDefault: false,
      claimWriteFallback: false,
    });
    expect(applyTerminalCopyEvent("", { setData: vi.fn() })).toEqual({
      preventDefault: false,
      claimWriteFallback: false,
    });
  });

  it("primes the current selection before a copy event with no clipboardData", () => {
    const input = {
      value: "stale",
      selectionStart: 0,
      selectionEnd: 0,
      select() {
        this.selectionStart = 0;
        this.selectionEnd = this.value.length;
      },
    };
    primeTerminalCopyInput(input, "git status");
    expect(applyTerminalCopyEvent("git status", null)).toEqual({
      preventDefault: false,
      claimWriteFallback: false,
    });
    expect(input.value).toBe("git status");
    expect(input.selectionStart).toBe(0);
    expect(input.selectionEnd).toBe(10);
  });
});

describe("primeTerminalCopyInput", () => {
  it("does not wipe an IME candidate that replaced the primed copy", () => {
    const input = { value: "", select() {} };
    primeTerminalCopyInput(input, "git status");
    input.value = "あ";
    clearPrimedTerminalCopyInput(input, "git status");
    expect(input.value).toBe("あ");
  });
});

describe("isTerminalCompositionKey", () => {
  const event = (
    overrides: Partial<Pick<KeyboardEvent, "isComposing" | "key" | "keyCode">> = {},
  ) => ({
    isComposing: false,
    key: "a",
    keyCode: 65,
    ...overrides,
  });

  it("treats in-progress IME keydowns as composition so the copy primer cannot wipe them", () => {
    expect(isTerminalCompositionKey(event({ isComposing: true }), false)).toBe(true);
    expect(isTerminalCompositionKey(event(), true)).toBe(true);
    expect(isTerminalCompositionKey(event({ key: "Process" }), false)).toBe(true);
    expect(isTerminalCompositionKey(event({ keyCode: 229 }), false)).toBe(true);
  });
});

describe("application mouse reporting", () => {
  it("drops repeated motion reports until another mouse action resets the cell", () => {
    const first = resolveTerminalMouseData("motion", "\u001b[<35;8;4M", "");
    expect(first).toEqual({ send: true, nextMotionData: "\u001b[<35;8;4M" });

    const duplicate = resolveTerminalMouseData("motion", "\u001b[<35;8;4M", first.nextMotionData);
    expect(duplicate).toEqual({ send: false, nextMotionData: "\u001b[<35;8;4M" });

    const press = resolveTerminalMouseData("press", "\u001b[<0;8;4M", duplicate.nextMotionData);
    expect(press).toEqual({ send: true, nextMotionData: "" });

    expect(resolveTerminalMouseData("motion", "\u001b[<35;8;4M", press.nextMotionData)).toEqual({
      send: true,
      nextMotionData: "\u001b[<35;8;4M",
    });
  });
});

describe("terminalContentOriginY", () => {
  it("keeps the prompt stationary while a drag crosses row boundaries", () => {
    for (let height = 88; height < 104; height += 1) {
      const rows = Math.max(1, Math.floor((height - 8) / 16));
      const origin = terminalContentOriginY(height, 4, rows, 16, true);
      expect(origin + rows * 16).toBe(height - 4);
    }
  });
});

describe("terminalWheelDeltaRows", () => {
  it("accumulates fractional pixel deltas across events", () => {
    let remainder = 0;
    let scrolled = 0;
    for (let index = 0; index < 4; index += 1) {
      const result = terminalWheelDeltaRows({ deltaY: 5, deltaMode: 0 }, 16, 24, remainder);
      remainder = result.remainder;
      scrolled += result.rows;
    }
    expect(scrolled).toBe(1);
    expect(remainder).toBeCloseTo(4 / 16);
  });
});

// regression: #19492 drag selection scrolled one row per tick however far past the edge
describe("terminalSelectionAutoscrollRows", () => {
  it("scrolls more rows per tick the farther the pointer is past an edge", () => {
    const top = 100;
    const bottom = 500;
    expect(terminalSelectionAutoscrollRows(300, top, bottom)).toBe(0);
    expect(terminalSelectionAutoscrollRows(99, top, bottom)).toBe(-1);
    expect(terminalSelectionAutoscrollRows(75, top, bottom)).toBe(-8);
    expect(terminalSelectionAutoscrollRows(501, top, bottom)).toBe(1);
    expect(terminalSelectionAutoscrollRows(525, top, bottom)).toBe(8);
    expect(terminalSelectionAutoscrollRows(550, top, bottom)).toBe(15);
    expect(terminalSelectionAutoscrollRows(2_000, top, bottom)).toBe(15);
  });
});

describe("advanceTerminalSelectionClickSequence", () => {
  it("recognizes stationary double and triple pointer presses without PointerEvent.detail", () => {
    const first = advanceTerminalSelectionClickSequence(null, {
      clientX: 20,
      clientY: 30,
      timeStamp: 1_000,
    });
    const second = advanceTerminalSelectionClickSequence(first, {
      clientX: 22,
      clientY: 29,
      timeStamp: 1_200,
    });
    const third = advanceTerminalSelectionClickSequence(second, {
      clientX: 21,
      clientY: 31,
      timeStamp: 1_400,
    });

    expect([first.count, second.count, third.count]).toEqual([1, 2, 3]);
  });
});

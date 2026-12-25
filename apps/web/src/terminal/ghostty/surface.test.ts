import { describe, expect, it, vi } from "vitest";
import { key, createHarness } from "./test/surfaceHarness";
import { GhosttyTerminalCore } from "./core";
import type { GhosttyTerminalSurface } from "./surface";
import { orderTerminalInput } from "../../state/terminalInputOrder";
describe("GhosttyTerminalSurface visibility", () => {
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

  it("sends Android lowercase text once when keydown precedes textarea input", async () => {
    vi.stubGlobal("navigator", { platform: "Linux armv8l", userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    const first = key(surface, "a", "KeyA", { keyCode: 65 });
    typeChar(surface, "a");
    key(surface, "a", "KeyA", {}, "keyup");
    key(surface, "Process", "", { keyCode: 229 });
    typeChar(surface, "q");
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["a", "q"]);
    expect(first.defaultPrevented).toBe(false);
  });

  it("lets Android composition own the initial lowercase key even with Kitty releases", async () => {
    vi.stubGlobal("navigator", { platform: "Linux armv8l", userAgent: "Android" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    surface.write("\x1b[>11u");
    key(surface, "a", "KeyA");
    compose(surface, "compositionstart", "");
    compose(surface, "compositionend", "aq");
    key(surface, "a", "KeyA", {}, "keyup");
    expect(harness.onData.mock.calls).toEqual([["aq"]]);
  });

  it("keeps Android uppercase, symbols and hardware shortcuts on the key encoder", async () => {
    vi.stubGlobal("navigator", { platform: "Linux armv8l", userAgent: "Android" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    const encode = vi.spyOn(GhosttyTerminalCore.prototype, "encodeKey");
    key(surface, "A", "KeyA");
    key(surface, "!", "Digit1");
    key(surface, "a", "KeyA", { ctrlKey: true });
    key(surface, "b", "KeyB", { altKey: true });
    key(surface, "c", "KeyC", { metaKey: true });
    key(surface, "d", "KeyD", { shiftKey: true });
    expect(encode.mock.calls.map(([event]) => event.key)).toEqual(["A", "!", "a", "b", "c", "d"]);
    expect(harness.onData.mock.calls.slice(0, 3)).toEqual([["A"], ["!"], ["\x01"]]);
  });

  it("still sends desktop lowercase on keydown without an input event", async () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64", userAgent: "Mozilla/5.0 (X11; Linux x86_64)" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });
    expect(key(surface, "a", "KeyA").defaultPrevented).toBe(true);
    expect(harness.onData.mock.calls).toEqual([["a"]]);
  });

  it("shows a Korean IME composition at the cursor until it commits, then sends it once", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create();
    surface.write("$ ");
    harness.flushFrame();
    const preedit = surface.preedit;
    expect(preedit.hidden).toBe(true);

    const drawn = () => harness.paint.mock.calls.filter(([kind]) => kind === "fillText").map(([, args]) => args[0]);
    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "ㅎ");
    compose(surface, "compositionupdate", "하");
    harness.paint.mockClear();
    compose(surface, "compositionupdate", "한");
    // The grid shows it at once. The element keeps the text and stays out of sight.
    expect(drawn()).toContain("한");
    expect(preedit.hidden).toBe(true);
    expect(preedit.textContent).toBe("한");
    expect(harness.onData).not.toHaveBeenCalled();

    surface.input.value = "한";
    harness.paint.mockClear();
    compose(surface, "compositionend", "한");
    expect(drawn()).not.toContain("한");
    expect(preedit.textContent).toBe("");
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["한"]);
  });

  it("shows a composition during an open synchronized update without ending or sampling it", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create();
    surface.write("$ ");
    harness.flushFrame();
    surface.write("\x1b[?2026h\x1b[2Jhalf");
    harness.snapshot.mockClear();
    harness.paint.mockClear();
    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "한");
    const drawn = harness.paint.mock.calls.filter(([kind]) => kind === "fillText").map(([, args]) => args[0]);
    expect(drawn).toContain("한");
    expect(drawn).not.toContain("half");
    expect(harness.snapshot).not.toHaveBeenCalled();
  });

  it("shows a composition over the grid while the program hides its cursor", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create();
    surface.write("$ \x1b[?25l");
    harness.flushFrame();
    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "한");
    const { preedit } = surface;
    expect(preedit.hidden).toBe(false);
    expect(preedit.style.left).toBe(surface.input.style.left);
    expect(preedit.style.font).toContain("px");
    expect(preedit.style.color).toBe("rgb(255, 255, 255)");
    expect(preedit.style.backgroundColor).toBe("rgb(0, 0, 0)");
    surface.write("\x1b[?25h");
    harness.flushFrame();
    expect(preedit.hidden).toBe(true);
  });

  it("hides an abandoned composition when the input loses focus or the surface is disposed", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create();
    harness.flushFrame();
    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "に");
    expect(surface.preedit.textContent).toBe("に");
    surface.input.dispatchEvent(new Event("blur"));
    expect(surface.preedit.textContent).toBe("");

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
    surface.input.dispatchEvent(
      Object.assign(new Event("input"), {
        data: char,
        inputType: "insertText",
        isComposing: false,
      }),
    );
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
    surface.input.dispatchEvent(
      Object.assign(new Event("input"), { data: "ㅎ", isComposing: true }),
    );
    expect(surface.preedit.textContent).toBe("ㅎ");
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

  it.each([true, false])(
    "yields while encoding a large paste (bracketed: %s)",
    async (bracketed) => {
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
    },
  );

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
    expect(
      Math.max(...chunks.map((chunk) => new TextEncoder().encode(chunk).length)),
    ).toBeLessThanOrEqual(128 * 1024);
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
    expect(harness.onData.mock.calls.flat().some((data) => String(data).includes("a\nb"))).toBe(
      false,
    );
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

  it("commits Korean IME text and sends Return once when Return ends composition without compositionend", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });

    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "한");
    surface.input.value = "한";
    // Browser delivers non-composing Enter keydown without a preceding compositionend.
    const enter = key(surface, "Enter", "Enter", { isComposing: false, keyCode: 13 });
    expect(enter.defaultPrevented).toBe(true);
    expect(surface.preedit.hidden).toBe(true);
    expect(surface.input.value).toBe("");
    // Late duplicate compositionend or commit input for the same syllable must not double-send.
    compose(surface, "compositionend", "한");
    surface.input.value = "한";
    surface.input.dispatchEvent(
      Object.assign(new Event("input"), {
        data: "한",
        inputType: "insertFromComposition",
        isComposing: false,
      }),
    );
    expect(harness.onData.mock.calls).toEqual([["한"], ["\r"]]);

    // A fresh composition of the same syllable right after still commits cleanly.
    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "한");
    surface.input.value = "한";
    compose(surface, "compositionend", "한");
    expect(harness.onData.mock.calls).toEqual([["한"], ["\r"], ["한"]]);
  });

  it("handles compositionend-less Return delivered via insertLineBreak input without double CR or duplication", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" });
    const harness = createHarness();
    const surface = await harness.create({ beforeKey: () => true });

    compose(surface, "compositionstart", "");
    compose(surface, "compositionupdate", "글");
    surface.input.value = "글\n";
    surface.input.dispatchEvent(
      Object.assign(new Event("input"), {
        data: null,
        inputType: "insertLineBreak",
        isComposing: false,
      }),
    );
    // Late trailing compositionend for "글" must be suppressed.
    compose(surface, "compositionend", "글");
    expect(surface.preedit.hidden).toBe(true);
    expect(surface.input.value).toBe("");
    expect(harness.onData.mock.calls).toEqual([["글"], ["\r"]]);
  });

  it("executes viewer-scoped OSC 52 copies only for the active focused viewer and refuses queries, clears, replay, and >100 KiB", async () => {
    const copied: string[] = [];
    const harness = createHarness();
    let windowFocused = true;
    Object.assign(document, { hasFocus: () => windowFocused });
    const surface = await harness.create({
      beforeKey: () => true,
      onClipboardWrite: (text) => {
        copied.push(text);
      },
    });
    const toB64 = (s: string) => Buffer.from(s, "utf8").toString("base64");

    // Unfocused viewer: refused.
    surface.write(`\x1b]52;c;${toB64("unfocused")}\x07`);
    expect(copied).toEqual([]);

    // Focused viewer: allowed.
    surface.focus();
    surface.input.dispatchEvent(new Event("focus"));
    surface.write(`\x1b]52;c;${toB64("focused-한글-🚀")}\x07`);
    expect(copied).toEqual(["focused-한글-🚀"]);

    // Window unfocused: refused even when textarea is activeElement.
    windowFocused = false;
    surface.write(`\x1b]52;c;${toB64("window-blurred")}\x07`);
    expect(copied).toEqual(["focused-한글-🚀"]);
    windowFocused = true;

    // History replay / reset: refused.
    surface.resetAndWrite(`\x1b]52;c;${toB64("replayed")}\x07`);
    expect(copied).toEqual(["focused-한글-🚀"]);

    // Query (?) and clear (""): refused, and Ghostty WASM emits zero PTY response.
    surface.write("\x1b]52;c;?\x07\x1b]52;c;?\x1b\\\x1b]52;c;\x07\x1b]52;;\x1b\\");
    expect(copied).toEqual(["focused-한글-🚀"]);
    expect(harness.onData).not.toHaveBeenCalled();

    // >100 KiB payload: refused; exact 100 KiB payload: accepted (even paced across multiple frames).
    const drain = () => {
      for (let i = 0; i < 20; i += 1) harness.flushFrame();
    };
    const over100k = Buffer.alloc(100 * 1024 + 1, 0x61).toString("base64");
    surface.write(`\x1b]52;c;${over100k}\x07`);
    drain();
    expect(copied).toEqual(["focused-한글-🚀"]);
    const exact100k = Buffer.alloc(100 * 1024, 0x62).toString("base64");
    surface.write(`\x1b]52;c;${exact100k}\x07`);
    drain();
    expect(copied).toHaveLength(2);
    expect(copied[1]!.length).toBe(100 * 1024);
  });

  it("does not execute queued hidden-tab OSC 52 copies when returning to visibility, then resumes live copies", async () => {
    const copied: string[] = [];
    const harness = createHarness();
    Object.assign(document, { hasFocus: () => true });
    const surface = await harness.create({
      beforeKey: () => true,
      onClipboardWrite: (text) => {
        copied.push(text);
      },
    });
    const toB64 = (s: string) => Buffer.from(s, "utf8").toString("base64");
    surface.focus();
    surface.input.dispatchEvent(new Event("focus"));

    // Hide the document while the terminal textarea remains activeElement/focused.
    Object.assign(document, { hidden: true });
    document.dispatchEvent(new Event("visibilitychange"));
    // Exceed initial 16 KiB background budget so the OSC 52 lands in the queued hidden backlog
    // (<= 256 KiB single return burst) AND test a > 256 KiB final return burst as well.
    surface.write("x".repeat(20_000) + `\x1b]52;c;${toB64("stale-single-burst")}\x07`);
    expect(copied).toEqual([]);

    // Return to visibility: single-burst drain must still suppress stale OSC 52.
    Object.assign(document, { hidden: false });
    document.dispatchEvent(new Event("visibilitychange"));
    harness.flushFrame();
    expect(copied).toEqual([]);

    // Multi-burst hidden backlog (> 256 KiB): final return burst must also suppress stale OSC 52.
    Object.assign(document, { hidden: true });
    document.dispatchEvent(new Event("visibilitychange"));
    surface.write("y".repeat(300_000) + `\x1b]52;c;${toB64("stale-final-burst")}\x07`);
    Object.assign(document, { hidden: false });
    document.dispatchEvent(new Event("visibilitychange"));
    for (let i = 0; i < 6; i += 1) harness.flushFrame();
    expect(copied).toEqual([]);

    // Fresh live OSC 52 after return completes executes normally.
    surface.write(`\x1b]52;c;${toB64("live-after-return")}\x07`);
    expect(copied).toEqual(["live-after-return"]);
  });

  it("renders raw Uint8Array chunks cleanly across split Korean and emoji UTF-8 byte boundaries", async () => {
    const harness = createHarness();
    const surface = await harness.create();
    const bytes = new TextEncoder().encode("안녕🚀OK");
    // Split mid-Korean (after 2 bytes of '안') and mid-emoji (after 2 bytes of '🚀').
    surface.write(bytes.subarray(0, 2));
    surface.write(bytes.subarray(2, 8));
    surface.write(bytes.subarray(8));
    harness.flushFrame();
    surface.selectAll();
    expect(surface.getSelection().trim()).toBe("안녕🚀OK");
  });
});

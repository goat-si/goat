import { describe, expect, it, vi } from "vitest";
import { key, createHarness } from "./test/surfaceHarness";
import { GhosttyTerminalCore } from "./core";
import type { GhosttyTerminalSurface } from "./surface";
import { orderTerminalInput } from "../../state/terminalInputOrder";
import { contrastRatio } from "../../lib/colorLuminance";

const LINUX = { platform: "Linux x86_64" };
const MAC = { platform: "MacIntel" };
const ANDROID = { platform: "Linux armv8l", userAgent: "Android" };
const ALLOW_KEYS = { beforeKey: () => true };
const toB64 = (s: string) => Buffer.from(s, "utf8").toString("base64");

const compose = (surface: GhosttyTerminalSurface, type: string, data: string) =>
  surface.input.dispatchEvent(Object.assign(new Event(type), { data }));
const dispatchInput = (surface: GhosttyTerminalSurface, init: Record<string, unknown>) =>
  surface.input.dispatchEvent(Object.assign(new Event("input"), init));
const fire = (target: EventTarget, type: string) => target.dispatchEvent(new Event(type));

function startCompose(surface: GhosttyTerminalSurface, ...updates: string[]) {
  compose(surface, "compositionstart", "");
  for (const data of updates) compose(surface, "compositionupdate", data);
}

function typeChar(surface: GhosttyTerminalSurface, char: string) {
  surface.input.value = char;
  dispatchInput(surface, { data: char, inputType: "insertText", isComposing: false });
}

function paste(surface: GhosttyTerminalSurface, text: string) {
  surface.input.dispatchEvent(
    Object.assign(new Event("paste", { cancelable: true }), { clipboardData: { getData: () => text } }),
  );
}

function setDocumentHidden(hidden: boolean) {
  Object.assign(document, { hidden });
  fire(document, "visibilitychange");
}

function echoAfter(surface: GhosttyTerminalSurface, text: string, ms = 150) {
  vi.advanceTimersByTime(ms);
  surface.write(text);
}

async function setupSurface(
  nav?: Record<string, unknown>,
  options?: Parameters<ReturnType<typeof createHarness>["create"]>[0],
) {
  if (nav) vi.stubGlobal("navigator", nav);
  const harness = createHarness();
  const surface = await harness.create(options);
  const sent = () => harness.onData.mock.calls.map(([data]) => data);
  const drawn = () => harness.paint.mock.calls.filter(([kind]) => kind === "fillText").map(([, args]) => args[0]);
  return { harness, surface, sent, drawn };
}

async function slowEchoSurface() {
  const ctx = await setupSurface(MAC, { ...ALLOW_KEYS, predictiveEcho: true });
  ctx.surface.write("$ ");
  ctx.harness.flushFrame();
  typeChar(ctx.surface, "l");
  expect(ctx.surface.prediction?.hidden).toBe(true);
  echoAfter(ctx.surface, "l");
  return { ...ctx, prediction: ctx.surface.prediction! };
}

describe("GhosttyTerminalSurface visibility", () => {
  it("preserves shell Ctrl+A and ordinary application navigation", async () => {
    const { surface, sent } = await setupSurface(LINUX, ALLOW_KEYS);
    key(surface, "a", "KeyA", { ctrlKey: true });
    for (const navKey of ["PageUp", "PageDown", "Home", "End"]) key(surface, navKey, navKey);
    expect(sent()).toEqual(["\x01", "\x1b[5~", "\x1b[6~", "\x1b[H", "\x1b[F"]);
    expect(surface.hasSelection()).toBe(false);
  });

  it("sends nothing for Ctrl+Shift+C or Ctrl+Insert without a selection but keeps Ctrl+C", async () => {
    const { harness, surface, sent } = await setupSurface(LINUX, ALLOW_KEYS);
    key(surface, "C", "KeyC", { ctrlKey: true, shiftKey: true });
    key(surface, "Insert", "Insert", { ctrlKey: true });
    expect(harness.onData).not.toHaveBeenCalled();
    key(surface, "c", "KeyC", { ctrlKey: true });
    key(surface, "Insert", "Insert", { ctrlKey: true, altKey: true });
    expect(sent()).toEqual(["\x03", "\x1b[2;7~"]);
  });

  it("sends nothing for Cmd+C on macOS without a selection", async () => {
    const { harness, surface } = await setupSurface(MAC, ALLOW_KEYS);
    key(surface, "c", "KeyC", { metaKey: true });
    expect(harness.onData).not.toHaveBeenCalled();
  });

  it("skips middle-click selection paste when the desktop turned primary paste off", async () => {
    const { harness, surface } = await setupSurface(LINUX);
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
    const { harness, surface } = await setupSurface(LINUX, ALLOW_KEYS);
    Object.assign(surface.input, { select() {} });
    const execCommand = vi.fn(() => true);
    Object.assign(document, { execCommand });
    surface.write("SELECTED_OUTPUT");
    surface.selectAll();
    // Russian layout: Cyrillic Es (U+0421) on physical KeyC.
    key(surface, "С", "KeyC", { ctrlKey: true, shiftKey: true });
    expect(execCommand).toHaveBeenCalledWith("copy");
    expect(harness.onData).not.toHaveBeenCalled();
  });

  it("leaves modified history keys with alternate-screen applications", async () => {
    const { surface, sent } = await setupSurface(LINUX, ALLOW_KEYS);
    surface.write("\x1b[?1049happ");
    key(surface, "PageUp", "PageUp", { shiftKey: true });
    key(surface, "End", "End", { ctrlKey: true, shiftKey: true });
    expect(sent()).toEqual(["\x1b[5;2~", "\x1b[1;6F"]);
    surface.selectAll();
    expect(surface.getSelection()).toBe("app");
    surface.write("\x1b[?1049l");
    expect(surface.getSelection()).toBe("");
  });

  it("suppresses local shortcut releases in Kitty sessions, including read-only observers", async () => {
    const { harness, surface } = await setupSurface(LINUX, ALLOW_KEYS);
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
    const { surface, sent } = await setupSurface(undefined, ALLOW_KEYS);
    surface.write("\x1b[>11u");
    key(surface, "a", "KeyA");
    key(surface, "a", "KeyA", {}, "keyup");
    key(surface, "Control", "ControlLeft", { ctrlKey: true });
    key(surface, "d", "KeyD", { ctrlKey: true }, "keydown", window);
    key(surface, "d", "KeyD", { ctrlKey: true }, "keyup");
    key(surface, "Control", "ControlLeft", {}, "keyup");
    expect(sent()).toEqual(["\x1b[97u", "\x1b[97;1:3u", "\x1b[57442;5u", "\x1b[57442;1:3u"]);
  });

  it("keeps a held Kitty press through focus changes and an app-consumed repeat", async () => {
    let consumeRepeat = false;
    const { surface, sent } = await setupSurface(undefined, { beforeKey: () => !consumeRepeat });
    surface.write("\x1b[>11u");
    key(surface, "a", "KeyA");
    key(surface, "a", "KeyA", { repeat: true });
    fire(surface.input, "blur");
    fire(window, "blur");
    fire(window, "focus");
    fire(surface.input, "focus");
    consumeRepeat = true;
    key(surface, "a", "KeyA", { repeat: true });
    key(surface, "a", "KeyA", {}, "keyup");
    expect(sent()).toEqual(["\x1b[97u", "\x1b[97;1:2u", "\x1b[97;1:3u"]);
  });

  it("reports focus transitions only while DEC 1004 is enabled", async () => {
    const { harness, surface, sent } = await setupSurface(LINUX);
    surface.write("\x1b[?1004h");
    surface.focus();
    surface.focus();
    fire(surface.input, "blur");
    fire(surface.input, "blur");
    expect(sent()).toEqual(["\x1b[I", "\x1b[O"]);

    harness.onData.mockClear();
    surface.write("\x1b[?1004l");
    surface.focus();
    fire(surface.input, "blur");
    expect(sent()).toEqual([]);
  });

  it("reports the blur of an input focused while the surface was still loading", async () => {
    vi.stubGlobal("navigator", LINUX);
    const harness = createHarness();
    const pending = harness.create();
    harness.mount.children[1]?.focus();
    const surface = await pending;
    surface.write("\x1b[?1004h");
    fire(surface.input, "blur");
    expect(harness.onData.mock.calls.map(([data]) => data)).toEqual(["\x1b[O"]);
  });

  it("honors host interception, IME candidates, and AltGr before local shortcuts", async () => {
    let allow = false;
    const { harness, surface } = await setupSurface(LINUX, { beforeKey: () => allow });
    surface.write("hello\x1b[>31u");
    key(surface, "a", "KeyA", { ctrlKey: true, shiftKey: true });
    key(surface, "a", "KeyA", {}, "keyup");
    expect(surface.hasSelection()).toBe(false);

    allow = true;
    surface.input.value = "候補";
    for (const extra of [{ isComposing: true }, { keyCode: 229 }, { altKey: true, getModifierState: (m: string) => m === "AltGraph" }]) {
      key(surface, "a", "KeyA", { ctrlKey: true, shiftKey: true, ...extra });
      key(surface, "a", "KeyA", {}, "keyup");
    }
    expect(surface.input.value).toBe("候補");
    expect(surface.hasSelection()).toBe(false);
    expect(harness.onData).not.toHaveBeenCalled();
  });

  it("sends Android lowercase text once when keydown precedes textarea input", async () => {
    const { surface, sent } = await setupSurface({ platform: "Linux armv8l", userAgent: "Mozilla/5.0 (Linux; Android 14)" }, ALLOW_KEYS);
    const first = key(surface, "a", "KeyA", { keyCode: 65 });
    typeChar(surface, "a");
    key(surface, "a", "KeyA", {}, "keyup");
    key(surface, "Process", "", { keyCode: 229 });
    typeChar(surface, "q");
    expect(sent()).toEqual(["a", "q"]);
    expect(first.defaultPrevented).toBe(false);
  });

  it("lets Android composition own the initial lowercase key even with Kitty releases", async () => {
    const { harness, surface } = await setupSurface(ANDROID, ALLOW_KEYS);
    surface.write("\x1b[>11u");
    key(surface, "a", "KeyA");
    compose(surface, "compositionstart", "");
    compose(surface, "compositionend", "aq");
    key(surface, "a", "KeyA", {}, "keyup");
    expect(harness.onData.mock.calls).toEqual([["aq"]]);
  });

  it("keeps Android uppercase, symbols and hardware shortcuts on the key encoder", async () => {
    const { harness, surface } = await setupSurface(ANDROID, ALLOW_KEYS);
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
    const { harness, surface } = await setupSurface({ platform: "Linux x86_64", userAgent: "Mozilla/5.0 (X11; Linux x86_64)" }, ALLOW_KEYS);
    expect(key(surface, "a", "KeyA").defaultPrevented).toBe(true);
    expect(harness.onData.mock.calls).toEqual([["a"]]);
  });

  it("shows a Korean IME composition at the cursor until it commits, then sends it once", async () => {
    const { harness, surface, sent, drawn } = await setupSurface(MAC);
    surface.write("$ ");
    harness.flushFrame();
    const { preedit } = surface;
    expect(preedit.hidden).toBe(true);

    startCompose(surface, "ㅎ", "하");
    harness.paint.mockClear();
    compose(surface, "compositionupdate", "한");
    expect(drawn()).toContain("한");
    expect(preedit.hidden).toBe(true);
    expect(preedit.textContent).toBe("한");
    expect(harness.onData).not.toHaveBeenCalled();

    surface.input.value = "한";
    harness.paint.mockClear();
    compose(surface, "compositionend", "한");
    expect(drawn()).not.toContain("한");
    expect(preedit.textContent).toBe("");
    expect(sent()).toEqual(["한"]);
  });

  it("shows a composition during an open synchronized update without ending or sampling it", async () => {
    const { harness, surface, drawn } = await setupSurface(MAC);
    surface.write("$ ");
    harness.flushFrame();
    surface.write("\x1b[?2026h\x1b[2Jhalf");
    harness.snapshot.mockClear();
    harness.paint.mockClear();
    startCompose(surface, "한");
    expect(drawn()).toContain("한");
    expect(drawn()).not.toContain("half");
    expect(harness.snapshot).not.toHaveBeenCalled();
  });

  it("shows a composition over the grid while the program hides its cursor", async () => {
    const { harness, surface } = await setupSurface(MAC);
    surface.write("$ \x1b[?25l");
    harness.flushFrame();
    startCompose(surface, "한");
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
    const { harness, surface } = await setupSurface(MAC);
    harness.flushFrame();
    startCompose(surface, "に");
    expect(surface.preedit.textContent).toBe("に");
    fire(surface.input, "blur");
    expect(surface.preedit.textContent).toBe("");

    startCompose(surface, "に");
    const { preedit } = surface;
    surface.dispose();
    expect(preedit.parentElement).toBeNull();
    expect(harness.onData).not.toHaveBeenCalled();
  });

  it("ends an abandoned composition on blur so keys after refocus reach the terminal", async () => {
    const { surface, sent } = await setupSurface(LINUX, ALLOW_KEYS);
    startCompose(surface, "ㅎ");
    surface.input.value = "ㅎ";
    fire(surface.input, "blur");
    expect(surface.input.value).toBe("");
    fire(surface.input, "focus");
    key(surface, "c", "KeyC", { ctrlKey: true });
    expect(sent()).toEqual(["\x03"]);
  });

  it("draws a slow echo at the cursor before it returns and drops it once echoed", async () => {
    const { surface, sent, prediction } = await slowEchoSurface();
    typeChar(surface, "s");
    expect(prediction.hidden).toBe(false);
    expect(prediction.textContent).toBe("s");
    expect(prediction.style.left).toBe(surface.input.style.left);
    expect(prediction.style.top).toBe(surface.input.style.top);
    echoAfter(surface, "s");
    expect(prediction.hidden).toBe(true);
    expect(sent()).toEqual(["l", "s"]);
  });

  it("never draws a predicted echo while an IME composes, nor for its commit or the keys after it", async () => {
    const { surface, sent, prediction } = await slowEchoSurface();
    typeChar(surface, "x");
    expect(prediction.textContent).toBe("x");
    compose(surface, "compositionstart", "");
    expect(prediction.hidden).toBe(true);
    compose(surface, "compositionupdate", "ㅎ");
    dispatchInput(surface, { data: "ㅎ", isComposing: true });
    expect(surface.preedit.textContent).toBe("ㅎ");
    expect(prediction.hidden).toBe(true);
    echoAfter(surface, "x");
    expect(prediction.hidden).toBe(true);
    surface.input.value = "한";
    compose(surface, "compositionend", "한");
    expect(prediction.hidden).toBe(true);
    typeChar(surface, "y");
    expect(prediction.hidden).toBe(true);
    expect(sent()).toEqual(["l", "x", "한", "y"]);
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
    const { surface: local } = await setupSurface(MAC, { ...ALLOW_KEYS, predictiveEcho: true });
    for (const char of "ls -la") {
      typeChar(local, char);
      echoAfter(local, char, 5);
    }
    typeChar(local, "x");
    expect(local.prediction?.hidden).toBe(true);
    local.dispose();

    const { surface, prediction } = await slowEchoSurface();
    surface.write("\x1b[?1049h");
    typeChar(surface, "j");
    echoAfter(surface, "j");
    typeChar(surface, "k");
    expect(prediction.hidden).toBe(true);

    expect((await createHarness().create(ALLOW_KEYS)).prediction).toBeNull();
  });

  it("ends the predicted echo on a paste, an encoded write and an ASCII composition commit", async () => {
    const { surface, prediction } = await slowEchoSurface();
    typeChar(surface, "x");
    expect(prediction.textContent).toBe("x");
    paste(surface, "y\n");
    expect(prediction.hidden).toBe(true);
    typeChar(surface, "z");
    expect(prediction.hidden).toBe(true);
    echoAfter(surface, "xy\r\nz");

    typeChar(surface, "a");
    echoAfter(surface, "a");
    typeChar(surface, "b");
    expect(prediction.textContent).toBe("b");
    expect(surface.sendEncodedInput("echo hi\r")).toBe(true);
    expect(prediction.hidden).toBe(true);
    typeChar(surface, "c");
    expect(prediction.hidden).toBe(true);
    echoAfter(surface, "c");

    compose(surface, "compositionstart", "");
    surface.input.value = "q";
    compose(surface, "compositionend", "q");
    expect(prediction.hidden).toBe(true);
    typeChar(surface, "r");
    expect(prediction.hidden).toBe(true);
  });

  it.each([true, false])("yields while encoding a large paste (bracketed: %s)", async (bracketed) => {
    const { harness, surface } = await setupSurface(undefined, ALLOW_KEYS);
    surface.write(bracketed ? "\x1b[?2004h" : "\x1b[?2004l");
    const head = "x".repeat(128 * 1024 - 1);
    const text = head + "😀\ufeff\r\n\x1b[201~\0\x7f";
    const encode = vi.spyOn(GhosttyTerminalCore.prototype, "encodePaste");

    paste(surface, text);
    expect(harness.onData).not.toHaveBeenCalled();
    expect(encode).not.toHaveBeenCalled();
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
        void orderTerminalInput(() => harness.onData("\x0c"));
        return false;
      },
    });
    const text = "x".repeat(256 * 1024);

    paste(surface, text);
    key(surface, "l", "KeyL", { ctrlKey: true });
    key(surface, "z", "KeyZ");
    expect(harness.onData).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(20);
    expect(harness.onData.mock.calls.flat()).toEqual([text, "\x0c", "z"]);

    key(surface, "l", "KeyL", { ctrlKey: true });
    expect(harness.onData).toHaveBeenLastCalledWith("\x0c");
  });

  it("sizes paste chunks by UTF-8 bytes", async () => {
    const { harness, surface } = await setupSurface(undefined, ALLOW_KEYS);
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
    const report = vi.fn();
    vi.stubGlobal("reportError", report);
    const { harness, surface } = await setupSurface(undefined, ALLOW_KEYS);
    const failure = new Error("write failed");
    harness.onData.mockImplementation((data) => { if (data === "z") throw failure; });

    paste(surface, "x".repeat(256 * 1024));
    key(surface, "z", "KeyZ");
    await vi.advanceTimersByTimeAsync(20);
    expect(report).toHaveBeenCalledWith(failure);
  });

  it("cancels an in-progress paste and subsequent input on dispose", async () => {
    const { harness, surface } = await setupSurface(undefined, ALLOW_KEYS);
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
    const { harness, surface } = await setupSurface(undefined, ALLOW_KEYS);
    paste(surface, "x".repeat(256 * 1024));
    key(surface, "z", "KeyZ");
    expect(surface.sendEncodedInput("queued")).toBe(true);
    surface.setInputBlocked(true);
    await vi.advanceTimersByTimeAsync(20);
    expect(harness.onData).not.toHaveBeenCalled();
    expect(surface.sendEncodedInput("later")).toBe(false);
  });

  it("refuses a queued bracketed code paste when the program turned bracketed paste off before it dispatched (GOAT 2 MUX-3)", async () => {
    const { harness, surface } = await setupSurface(undefined, ALLOW_KEYS);
    const mode = vi.spyOn(GhosttyTerminalCore.prototype, "isBracketedPaste").mockReturnValue(true);
    paste(surface, "x".repeat(256 * 1024));
    expect(surface.sendEncodedInput("\x1b[200~a\nb\x1b[201~", true)).toBe(true);
    mode.mockReturnValue(false);
    await vi.advanceTimersByTimeAsync(20);
    expect(harness.onData.mock.calls.flat().some((data) => String(data).includes("a\nb"))).toBe(false);
    expect(surface.sendEncodedInput("\x1b[200~c\x1b[201~", true)).toBe(false);
  });

  it.each(["native", "clipboard"])("pastes once when %s arrives first", async (first) => {
    const read = Promise.resolve("echo hi");
    const { harness, surface } = await setupSurface({ ...MAC, clipboard: { readText: () => read } }, ALLOW_KEYS);
    key(surface, "v", "KeyV", { metaKey: true });
    if (first === "native") paste(surface, "echo hi");
    await read;
    if (first === "clipboard") paste(surface, "echo hi");
    expect(harness.onData.mock.calls).toEqual([["echo hi"]]);
  });

  it.each(["V keyup", "blur", "Meta keyup without V keyup"])("accepts a later identical menu paste after %s", async (end) => {
    const read = Promise.resolve("echo hi");
    const { harness, surface } = await setupSurface({ ...MAC, clipboard: { readText: () => read } }, ALLOW_KEYS);
    key(surface, "v", "KeyV", { metaKey: true });
    await read;
    expect(harness.onData.mock.calls).toEqual([["echo hi"]]);
    if (end === "blur") fire(surface.input, "blur");
    else if (end === "V keyup") key(surface, "v", "KeyV", { metaKey: true }, "keyup");
    else key(surface, "Meta", "MetaLeft", {}, "keyup");
    paste(surface, "echo hi");
    expect(harness.onData.mock.calls).toEqual([["echo hi"], ["echo hi"]]);
  });

  it("commits Korean IME text and sends Return once when Return ends composition without compositionend", async () => {
    const { harness, surface } = await setupSurface(MAC, ALLOW_KEYS);
    startCompose(surface, "한");
    surface.input.value = "한";
    const enter = key(surface, "Enter", "Enter", { isComposing: false, keyCode: 13 });
    expect(enter.defaultPrevented).toBe(true);
    expect(surface.preedit.hidden).toBe(true);
    expect(surface.input.value).toBe("");

    compose(surface, "compositionend", "한");
    surface.input.value = "한";
    dispatchInput(surface, { data: "한", inputType: "insertFromComposition", isComposing: false });
    expect(harness.onData.mock.calls).toEqual([["한"], ["\r"]]);

    startCompose(surface, "한");
    surface.input.value = "한";
    compose(surface, "compositionend", "한");
    expect(harness.onData.mock.calls).toEqual([["한"], ["\r"], ["한"]]);
  });

  it("handles compositionend-less Return delivered via insertLineBreak input without double CR or duplication", async () => {
    const { harness, surface } = await setupSurface(MAC, ALLOW_KEYS);
    startCompose(surface, "글");
    surface.input.value = "글\n";
    dispatchInput(surface, { data: null, inputType: "insertLineBreak", isComposing: false });
    compose(surface, "compositionend", "글");
    expect(surface.preedit.hidden).toBe(true);
    expect(surface.input.value).toBe("");
    expect(harness.onData.mock.calls).toEqual([["글"], ["\r"]]);
  });

  it("executes viewer-scoped OSC 52 copies only for the active focused viewer and refuses queries, clears, replay, and >100 KiB", async () => {
    const copied: string[] = [];
    let windowFocused = true;
    const { harness, surface } = await setupSurface(undefined, { ...ALLOW_KEYS, onClipboardWrite: (text) => { copied.push(text); } });
    Object.assign(document, { hasFocus: () => windowFocused });

    surface.write(`\x1b]52;c;${toB64("unfocused")}\x07`);
    expect(copied).toEqual([]);

    surface.focus();
    fire(surface.input, "focus");
    surface.write(`\x1b]52;c;${toB64("focused-한글-🚀")}\x07`);
    expect(copied).toEqual(["focused-한글-🚀"]);

    windowFocused = false;
    surface.write(`\x1b]52;c;${toB64("window-blurred")}\x07`);
    expect(copied).toEqual(["focused-한글-🚀"]);
    windowFocused = true;

    surface.resetAndWrite(`\x1b]52;c;${toB64("replayed")}\x07`);
    expect(copied).toEqual(["focused-한글-🚀"]);

    surface.write("\x1b]52;c;?\x07\x1b]52;c;?\x1b\\\x1b]52;c;\x07\x1b]52;;\x1b\\");
    expect(copied).toEqual(["focused-한글-🚀"]);
    expect(harness.onData).not.toHaveBeenCalled();

    const drain = () => { for (let i = 0; i < 20; i += 1) harness.flushFrame(); };
    surface.write(`\x1b]52;c;${Buffer.alloc(100 * 1024 + 1, 0x61).toString("base64")}\x07`);
    drain();
    expect(copied).toEqual(["focused-한글-🚀"]);

    surface.write(`\x1b]52;c;${Buffer.alloc(100 * 1024, 0x62).toString("base64")}\x07`);
    drain();
    expect(copied).toHaveLength(2);
    expect(copied[1]!.length).toBe(100 * 1024);
  });

  it("does not execute queued hidden-tab OSC 52 copies when returning to visibility, then resumes live copies", async () => {
    const copied: string[] = [];
    const { harness, surface } = await setupSurface(undefined, { ...ALLOW_KEYS, onClipboardWrite: (text) => { copied.push(text); } });
    Object.assign(document, { hasFocus: () => true });
    surface.focus();
    fire(surface.input, "focus");

    setDocumentHidden(true);
    surface.write("x".repeat(20_000) + `\x1b]52;c;${toB64("stale-single-burst")}\x07`);
    expect(copied).toEqual([]);
    setDocumentHidden(false);
    harness.flushFrame();
    expect(copied).toEqual([]);

    setDocumentHidden(true);
    surface.write("y".repeat(300_000) + `\x1b]52;c;${toB64("stale-final-burst")}\x07`);
    setDocumentHidden(false);
    for (let i = 0; i < 6; i += 1) harness.flushFrame();
    expect(copied).toEqual([]);

    surface.write(`\x1b]52;c;${toB64("live-after-return")}\x07`);
    expect(copied).toEqual(["live-after-return"]);
  });

  it("renders raw Uint8Array chunks cleanly across split Korean and emoji UTF-8 byte boundaries", async () => {
    const { harness, surface } = await setupSurface();
    const bytes = new TextEncoder().encode("안녕🚀OK");
    surface.write(bytes.subarray(0, 2));
    surface.write(bytes.subarray(2, 8));
    surface.write(bytes.subarray(8));
    harness.flushFrame();
    surface.selectAll();
    expect(surface.getSelection().trim()).toBe("안녕🚀OK");
  });

  it("flushes Ctrl+C separately during input batching, strips trailing newlines on text drop, and enforces Light ANSI white contrast", async () => {
    const lightBg = { r: 251, g: 252, b: 253 };
    const { harness, surface, sent } = await setupSurface(LINUX, {
      ...ALLOW_KEYS,
      inputBatchMs: 4,
      theme: {
        background: lightBg, foreground: { r: 21, g: 23, b: 27 }, cursor: { r: 17, g: 94, b: 166 },
        palette: Array.from({ length: 16 }, (_, i) => (i === 7 || i === 15 ? { r: 255, g: 255, b: 255 } : { r: 165, g: 165, b: 165 })),
      },
    });
    key(surface, "a", "KeyA"); key(surface, "b", "KeyB");
    expect(sent()).toEqual([]);
    key(surface, "c", "KeyC", { ctrlKey: true });
    expect(sent()).toEqual(["ab", "\x03"]);
    key(surface, "d", "KeyD"); key(surface, "e", "KeyE");
    vi.advanceTimersByTime(4);
    expect(sent()).toEqual(["ab", "\x03", "de"]);

    harness.onData.mockClear();
    surface.write("\x1b[?2004h\x1b[37mW\x1b[97mB");
    harness.flushFrame();
    const row = harness.renderedSnapshot.rowData[0]!;
    expect(contrastRatio(row.cells[0]!.foreground, lightBg)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(row.cells[1]!.foreground, lightBg)).toBeGreaterThanOrEqual(4.5);

    const dragOver = Object.assign(new Event("dragover", { cancelable: true, bubbles: true }), { dataTransfer: { types: ["text/plain"], dropEffect: "none" } });
    harness.mount.dispatchEvent(dragOver);
    expect(dragOver.defaultPrevented).toBe(true);
    expect(dragOver.dataTransfer.dropEffect).toBe("copy");

    const dispatchDrop = (types: string[], text: string) => {
      const ev = Object.assign(new Event("drop", { cancelable: true, bubbles: true }), { dataTransfer: { types, getData: (t: string) => (t === "text/plain" ? text : "") } });
      harness.mount.dispatchEvent(ev);
      return ev;
    };
    expect(dispatchDrop(["text/plain"], "echo one\necho two\r\n\n").defaultPrevented).toBe(true);
    expect(sent()).toEqual(["\x1b[200~echo one\necho two\x1b[201~"]);
    harness.onData.mockClear();
    dispatchDrop(["text/plain"], "\r\n\n");
    expect(dispatchDrop(["application/x-goat-thread-context", "text/plain"], "thread-ref\n").defaultPrevented).toBe(false);
    expect(sent()).toEqual([]);
  });
});

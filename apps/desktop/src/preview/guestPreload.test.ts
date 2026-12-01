// Tests for the sandboxed browser guest preload:
// 1. Inlined IPC channel names match GuestProtocol.ts and only "electron" is required.
// 2. IME composition handling for Korean Hangul, Japanese Hiragana/Kanji, Chinese Pinyin,
//    Backspace during composition, and post-compositionend Enter commit guards.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import vm from "node:vm";
import ts from "typescript";
import * as GuestProtocol from "./GuestProtocol.ts";

interface RecordedIpcMessage {
  readonly channel: string;
  readonly payload: unknown;
}

interface PreloadHarness {
  readonly sent: RecordedIpcMessage[];
  readonly sentToHost: RecordedIpcMessage[];
  readonly dispatchWindow: (type: string, event: Record<string, unknown>) => void;
  readonly flushTimers: () => void;
  readonly advanceTime: (ms: number) => void;
}

function loadGuestPreload(): PreloadHarness {
  const source = readFileSync(new URL("./guestPreload.cts", import.meta.url), "utf8");
  const transpiled = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2022,
    },
  });

  const sent: RecordedIpcMessage[] = [];
  const sentToHost: RecordedIpcMessage[] = [];
  const ipcListeners = new Map<string, Array<(...args: unknown[]) => void>>();
  const windowListeners = new Map<string, Array<(event: Record<string, unknown>) => void>>();
  let nextTimerId = 1;
  let nowMs = 10_000;
  const timers = new Map<number, () => void>();

  const electronMock = {
    ipcRenderer: {
      send: (channel: string, payload?: unknown) => {
        // Clone across VM realm boundaries just as Electron IPC structured-clones messages.
        sent.push({ channel, payload: structuredClone(payload) });
      },
      sendToHost: (channel: string, payload?: unknown) => {
        sentToHost.push({ channel, payload: structuredClone(payload) });
      },
      on: (channel: string, listener: (...args: unknown[]) => void) => {
        const list = ipcListeners.get(channel) ?? [];
        list.push(listener);
        ipcListeners.set(channel, list);
      },
    },
  };

  const sandbox = {
    Date: { now: () => nowMs },
    require: (specifier: string) => {
      assert.equal(specifier, "electron");
      return electronMock;
    },
    window: {
      devicePixelRatio: 1,
      innerWidth: 1280,
      innerHeight: 720,
      addEventListener: (type: string, listener: (event: Record<string, unknown>) => void) => {
        const list = windowListeners.get(type) ?? [];
        list.push(listener);
        windowListeners.set(type, list);
      },
    },
    document: {
      querySelector: () => null,
    },
    requestAnimationFrame: (callback: () => void) => {
      const id = nextTimerId++;
      timers.set(id, callback);
      return id;
    },
    cancelAnimationFrame: (id: number) => {
      timers.delete(id);
    },
    setTimeout: (callback: () => void) => {
      const id = nextTimerId++;
      timers.set(id, callback);
      return id;
    },
    clearTimeout: (id: number) => {
      timers.delete(id);
    },
  };

  vm.runInNewContext(transpiled.outputText, sandbox, { filename: "guestPreload.cts" });

  return {
    sent,
    sentToHost,
    dispatchWindow: (type, event) => {
      for (const listener of windowListeners.get(type) ?? []) {
        listener(event);
      }
    },
    flushTimers: () => {
      while (timers.size > 0) {
        const entries = [...timers.entries()];
        timers.clear();
        for (const [, callback] of entries) callback();
      }
    },
    advanceTime: (ms: number) => {
      nowMs += ms;
    },
  };
}

const keyEvent = (over: Record<string, unknown> = {}): Record<string, unknown> => ({
  isTrusted: true,
  repeat: false,
  isComposing: false,
  defaultPrevented: false,
  key: "a",
  code: "KeyA",
  keyCode: 65,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  ...over,
});

describe("guestPreload", () => {
  it("uses the GuestProtocol.ts channel names", () => {
    const source = readFileSync(new URL("./guestPreload.cts", import.meta.url), "utf8");
    const inlined = Object.fromEntries(
      [...source.matchAll(/^const ([A-Z_]+_CHANNEL) = "([^"]+)";$/gmu)].map((match) => [match[1], match[2]]),
    );
    assert.deepEqual(Object.keys(inlined).sort(), [
      "HUMAN_INPUT_CHANNEL",
      "PAGE_UNHANDLED_SHORTCUT_CHANNEL",
      "POINTER_DOWN_HOST_CHANNEL",
      "RECORDING_CURSOR_CHANNEL",
      "RECORDING_INPUT_CHANNEL",
      "THUMB_PRESS_CHANNEL",
    ]);
    for (const [name, value] of Object.entries(inlined)) {
      assert.equal(value, (GuestProtocol as Record<string, string>)[name], name);
    }
    // Nothing but electron may be required by a sandboxed preload.
    assert.deepEqual([...source.matchAll(/require\("([^"]+)"\)/gu)].map((match) => match[1]), ["electron"]);
  });

  it("keeps human control alive via composition events without emitting raw keydowns during Korean Hangul (안세영)", () => {
    const harness = loadGuestPreload();

    // First Jamo keydown can arrive as Process/229 right before compositionstart.
    harness.dispatchWindow("keydown", keyEvent({ key: "Process", code: "KeyD", keyCode: 229, isComposing: false }));
    assert.deepEqual(harness.sent, []);

    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });

    // Remaining Jamo keystrokes for ㅇ ㅏ ㄴ ㅅ ㅔ ㅇ ㅕ ㅇ must not emit raw keydowns or shortcuts.
    for (const [code, key] of [
      ["KeyK", "Process"],
      ["KeyS", "Process"],
      ["KeyT", "Process"],
      ["KeyP", "Process"],
      ["KeyD", "Process"],
      ["KeyU", "Process"],
      ["KeyD", "Process"],
    ] as const) {
      harness.dispatchWindow("keydown", keyEvent({ key, code, keyCode: 229, isComposing: true }));
      harness.dispatchWindow("keyup", keyEvent({ key, code, keyCode: 229, isComposing: true }));
    }

    // Only the initial compositionstart keepalive fired; zero raw keydown IPC mid-composition.
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
    ]);

    // Commit syllable sequence.
    harness.dispatchWindow("compositionend", { isTrusted: true, data: "안세영" });
    harness.flushTimers();

    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
    ]);
  });

  it("handles Japanese Hiragana/Kanji (にほんご -> 日本語) Enter commit in both event orders without double-firing", () => {
    // Order A: keydown(Enter, isComposing=true) -> compositionend -> keyup(Enter)
    const orderA = loadGuestPreload();
    orderA.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    for (const ch of ["n", "i", "h", "o", "n", "g", "o"]) {
      orderA.dispatchWindow(
        "keydown",
        keyEvent({ key: "Process", code: `Key${ch.toUpperCase()}`, keyCode: 229, isComposing: true }),
      );
    }
    orderA.dispatchWindow("keydown", keyEvent({ key: " ", code: "Space", keyCode: 229, isComposing: true }));
    orderA.dispatchWindow("keydown", keyEvent({ key: "Enter", code: "Enter", keyCode: 229, isComposing: true }));
    assert.deepEqual(orderA.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
    ]);

    orderA.dispatchWindow("compositionend", { isTrusted: true, data: "日本語" });
    orderA.dispatchWindow("keyup", keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false }));
    orderA.flushTimers();

    assert.deepEqual(orderA.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
    ]);

    // Order B (post-compositionend paired Enter): compositionend -> keydown(Enter, isComposing=false) -> keyup(Enter)
    const orderB = loadGuestPreload();
    orderB.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    orderB.dispatchWindow("keydown", keyEvent({ key: "Process", code: "KeyN", keyCode: 229, isComposing: true }));
    orderB.dispatchWindow("compositionend", { isTrusted: true, data: "日本語" });
    orderB.dispatchWindow("keydown", keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false }));
    orderB.dispatchWindow("keyup", keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false }));
    orderB.flushTimers();

    // Paired Enter does not double-fire a raw keydown or forward shortcuts.
    assert.deepEqual(orderB.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
    ]);

    // A subsequent standalone Enter press after keyup is reported normally.
    orderB.dispatchWindow("keydown", keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false }));
    orderB.flushTimers();
    assert.deepEqual(orderB.sent.at(-1), {
      channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
      payload: { kind: "key", key: "Enter", code: "Enter" },
    });
  });

  it("handles Chinese Pinyin (nihao -> 你好) Enter commit and Backspace during composition", () => {
    const harness = loadGuestPreload();
    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    for (const ch of ["n", "i", "h", "a", "o"]) {
      harness.dispatchWindow(
        "keydown",
        keyEvent({ key: "Process", code: `Key${ch.toUpperCase()}`, keyCode: 229, isComposing: true }),
      );
    }
    // Backspace editing the preedit buffer while composing must not emit raw keydown human-input.
    harness.dispatchWindow("keydown", keyEvent({ key: "Backspace", code: "Backspace", keyCode: 8, isComposing: true }));
    harness.dispatchWindow("keydown", keyEvent({ key: "Process", code: "Backspace", keyCode: 229, isComposing: false }));
    harness.dispatchWindow("keydown", keyEvent({ key: "Process", code: "KeyO", keyCode: 229, isComposing: true }));
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
    ]);

    // Commit with Enter (with meta/ctrl chord guard checked too).
    harness.dispatchWindow("compositionend", { isTrusted: true, data: "你好" });
    harness.dispatchWindow(
      "keydown",
      keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false, metaKey: true }),
    );
    harness.flushTimers();

    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition" },
      },
    ]);
  });

  it("skips page-first shortcut forwarding during IME composition and forwards normal chords afterward", () => {
    const harness = loadGuestPreload();

    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    harness.sent.length = 0;
    harness.dispatchWindow(
      "keydown",
      keyEvent({ key: "=", code: "Equal", keyCode: 187, metaKey: true, isComposing: true }),
    );
    harness.dispatchWindow(
      "keydown",
      keyEvent({ key: "Process", code: "Equal", keyCode: 229, metaKey: true, isComposing: false }),
    );
    harness.flushTimers();
    assert.deepEqual(harness.sent, []);

    // End composition and clear the post-composition guard via keyup.
    harness.dispatchWindow("compositionend", { isTrusted: true, data: "안" });
    harness.dispatchWindow("keyup", keyEvent({ key: "Enter", code: "Enter", keyCode: 13 }));
    harness.sent.length = 0;

    // Normal unhandled Cmd+= now reports both human input and the unhandled shortcut.
    harness.dispatchWindow(
      "keydown",
      keyEvent({ key: "=", code: "Equal", keyCode: 187, metaKey: true, isComposing: false }),
    );
    harness.flushTimers();
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "key", key: "=", code: "Equal" },
      },
      {
        channel: GuestProtocol.PAGE_UNHANDLED_SHORTCUT_CHANNEL,
        payload: {
          key: "=",
          code: "Equal",
          ctrlKey: false,
          metaKey: true,
          altKey: false,
          shiftKey: false,
        },
      },
    ]);
  });

  it("resets composition state if the guest window blurs mid-composition", () => {
    const harness = loadGuestPreload();
    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    harness.sent.length = 0;
    harness.dispatchWindow("blur", { isTrusted: true });

    harness.dispatchWindow("keydown", keyEvent({ key: "a", code: "KeyA", keyCode: 65 }));
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "key", key: "a", code: "KeyA" },
      },
    ]);
  });

  it("throttles compositionupdate keepalives so long CJK compositions renew human control without spamming IPC", () => {
    const harness = loadGuestPreload();
    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    // Rapid compositionupdates within 250ms are throttled.
    harness.advanceTime(100);
    harness.dispatchWindow("compositionupdate", { isTrusted: true, data: "に" });
    harness.advanceTime(100);
    harness.dispatchWindow("compositionupdate", { isTrusted: true, data: "にほ" });
    assert.equal(harness.sent.length, 1);

    // Once >= 250ms elapses, compositionupdate renews the human-control lease.
    harness.advanceTime(100);
    harness.dispatchWindow("compositionupdate", { isTrusted: true, data: "にほん" });
    assert.equal(harness.sent.length, 2);

    // compositionend always renews immediately even inside the throttle window.
    harness.advanceTime(50);
    harness.dispatchWindow("compositionend", { isTrusted: true, data: "日本" });
    assert.equal(harness.sent.length, 3);
    assert.ok(
      harness.sent.every(
        (entry) =>
          entry.channel === GuestProtocol.HUMAN_INPUT_CHANNEL &&
          (entry.payload as { kind?: string }).kind === "composition",
      ),
    );
  });
});

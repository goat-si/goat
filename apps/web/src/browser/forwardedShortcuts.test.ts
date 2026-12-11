// @vitest-environment jsdom
// A binding of the person's on Cmd/Ctrl+Shift+R is forwarded out of a focused page, so the desktop hands the chord to
// the app instead of hard-reloading the page (apps/desktop/src/preview/Input.ts checks forwarded chords first).
import { afterEach, describe, expect, it } from "vitest";
import { forwardedPreviewShortcuts } from "./forwardedShortcuts";
import { getResolvedKeybindings, removeLocalKeybindingRule, upsertLocalKeybindingRule } from "../keybindingsStore";

const HARD_RELOAD = { key: "r", metaKey: false, ctrlKey: false, shiftKey: true, altKey: false, modKey: true };
const rules: Array<{ command: "chat.new" | "rightPanel.toggle" | "preview.refresh"; key: string }> = [];

afterEach(() => {
  for (const rule of rules.splice(0)) removeLocalKeybindingRule(rule);
});

function bind(rule: { command: "chat.new" | "rightPanel.toggle" | "preview.refresh"; key: string }) {
  expect(upsertLocalKeybindingRule(rule).ok).toBe(true);
  rules.push(rule);
}

const onHardReloadChord = (platform: string) =>
  forwardedPreviewShortcuts([], getResolvedKeybindings(), false, platform).filter(
    ({ shortcut }) => shortcut.key === "r" && shortcut.shiftKey && !shortcut.altKey,
  );

describe("forwardedPreviewShortcuts hard reload claim", () => {
  it("forwards nothing on the chord with the default keybindings", () => {
    expect(onHardReloadChord("MacIntel")).toEqual([]);
    expect(onHardReloadChord("Win32")).toEqual([]);
  });

  it("forwards a command the person bound to the chord, on macOS and elsewhere", () => {
    bind({ command: "chat.new", key: "mod+shift+r" });
    expect(onHardReloadChord("MacIntel")).toEqual([{ command: "chat.new", shortcut: HARD_RELOAD }]);
    expect(onHardReloadChord("Linux x86_64")).toEqual([{ command: "chat.new", shortcut: HARD_RELOAD }]);
  });

  it("adds no second entry for a forwarded layout command and leaves preview.refresh to the chord", () => {
    bind({ command: "rightPanel.toggle", key: "mod+shift+r" });
    expect(onHardReloadChord("MacIntel").map(({ command }) => command)).toEqual(["rightPanel.toggle"]);
    removeLocalKeybindingRule(rules.pop()!);
    bind({ command: "preview.refresh", key: "mod+shift+r" });
    expect(onHardReloadChord("MacIntel")).toEqual([]);
  });
});

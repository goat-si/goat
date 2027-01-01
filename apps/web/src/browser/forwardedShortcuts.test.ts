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
  it("forwards section toggles and sidebar jumps out of a focused page", () => {
    const forwarded = forwardedPreviewShortcuts([], getResolvedKeybindings(), false, "MacIntel");
    expect(forwarded).toContainEqual({ command: "sidebar.toggleSections", shortcut: expect.objectContaining({ key: "g", modKey: true, altKey: true, shiftKey: false }) });
    for (let n = 1; n <= 9; n++) expect(forwarded).toContainEqual({ command: `thread.jump.${n}`, shortcut: expect.objectContaining({ key: String(n), modKey: true, altKey: false, shiftKey: false }) });
  });

  it("forwards Command Palette (Cmd/Ctrl+K), File Picker, and Project Search out of a focused page (#10)", () => {
    const forwarded = forwardedPreviewShortcuts([], getResolvedKeybindings(), false, "MacIntel");
    expect(forwarded).toContainEqual({
      command: "commandPalette.toggle",
      shortcut: expect.objectContaining({ key: "k", modKey: true, shiftKey: false, altKey: false }),
    });
    expect(forwarded).toContainEqual({
      command: "filePicker.toggle",
      shortcut: expect.objectContaining({ modKey: true }),
    });
    expect(forwarded).toContainEqual({
      command: "projectSearch.toggle",
      shortcut: expect.objectContaining({ modKey: true }),
    });
  });

  it("keeps forwarding Cmd/Ctrl+W and Cmd/Ctrl+Shift+T to the right panel while the bot chat holds focus (#6310)", () => {
    document.body.innerHTML = '<div data-bot-chat-column><textarea id="composer"></textarea></div>';
    document.getElementById("composer")!.focus();
    try {
      for (const platform of ["MacIntel", "Win32"]) {
        const forwarded = forwardedPreviewShortcuts([], getResolvedKeybindings(), true, platform);
        expect(forwarded.some(({ command }) => String(command).startsWith("botTab."))).toBe(false);
        expect(forwarded).toContainEqual({ command: "rightPanel.close", shortcut: expect.objectContaining({ key: "w", modKey: true, shiftKey: false }) });
        expect(forwarded).toContainEqual({ command: "view.reopenClosed", shortcut: expect.objectContaining({ key: "t", modKey: true, shiftKey: true }) });
      }
    } finally {
      document.body.innerHTML = "";
    }
  });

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

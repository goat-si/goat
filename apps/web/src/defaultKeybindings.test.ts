// P6-K done-condition 3: GOAT 2's default shortcuts are GOAT 1's rules without those GOAT 2 has no handler for.
// The global core (rules that hold anywhere, not only in a feature's focus such as the terminal, file tree,
// preview, usage page, model picker or composer) is about 35 commands; feature keys stay as feature defaults.
import { describe, expect, it } from "vitest";
import { DEFAULT_KEYBINDINGS, DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { buildKeybindingRows } from "./components/settings/KeybindingsSettings.logic";

const FEATURE_CONTEXTS = [
  "terminalFocus",
  "previewFocus",
  "fileViewFocus",
  "fileTreeFocus",
  "usagePageOpen",
  "modelPickerOpen",
  "composerFocus",
  "rightPanelOpen",
  "botChatFocus",
];

function isFeatureScoped(when: string | undefined): boolean {
  if (when === undefined) return false;
  return when
    .split("&&")
    .map((term) => term.trim())
    .some((term) => FEATURE_CONTEXTS.some((context) => term === context));
}

// GOAT 1 packages/shared/src/keybindings.ts @ 916b5ccc1b2 rules with no GOAT 2 handler (lane doc lists the lines).
const DROPPED: ReadonlyArray<readonly [key: string, command: string]> = [
  ["mod+shift+b", "threadPanel.toggle"],
  ["mod+alt+shift+t", "themeEditor.toggle"],
  ["alt+arrowup", "thread.editQueuedMessage"],
  ["mod+alt+enter", "composer.sendAndNewThread"],
  ["mod+alt+shift+j", "goatBot.nextAsk"],
  ["mod+n", "notes.new"],
  ["mod+\\", "notes.toggleList"],
  ["mod+shift+g", "composer.branch"],
  ["mod+shift+k", "pullRequest.copyNumber"],
  ["mod+z", "thread.undo"],
];

describe("GOAT 2 default keybindings", () => {
  it("leave out every GOAT 1 rule GOAT 2 has no handler for", () => {
    for (const [key, command] of DROPPED) {
      expect(DEFAULT_KEYBINDINGS.find((rule) => rule.key === key && rule.command === command), command).toBeUndefined();
    }
  });

  it("keep the core the PRD names, with GOAT 1's keys", () => {
    const keyOf = (command: string) => DEFAULT_KEYBINDINGS.filter((rule) => rule.command === command).map((rule) => rule.key);
    expect(keyOf("workspace.focusNext")).toEqual(["f6", "mod+f6"]);
    expect(keyOf("workspace.focusPrevious")).toEqual(["shift+f6", "mod+shift+f6"]);
    expect(keyOf("rightPanel.toggleMaximized")).toEqual([]);
    expect(keyOf("commandPalette.toggle")).toEqual(["mod+k"]);
    expect(keyOf("filePicker.toggle")).toEqual(["mod+p"]);
    expect(keyOf("sidebar.toggle")).toEqual(["mod+b"]);
    expect(keyOf("sidebar.toggleSections")).toEqual(["mod+alt+g"]);
    expect(keyOf("terminal.toggle")).toEqual(["mod+j"]);
    expect(keyOf("sideChat.toggle")).toEqual(["mod+/"]);
    expect(keyOf("usage.open")).toEqual(["mod+u"]);
    expect(keyOf("settings.open")).toEqual(["mod+,"]);
    expect(keyOf("shortcuts.help")).toEqual(["mod+shift+/"]);
    expect(keyOf("chat.find")).toEqual(["mod+f"]);
    expect(keyOf("projectSearch.toggle")).toEqual(["mod+shift+f"]);
    expect(keyOf("files.find")).toEqual(["mod+f"]);
    expect(keyOf("preview.find")).toEqual(["mod+f"]);
    expect(keyOf("inbox.open")).toEqual([]);
    expect(keyOf("workspace.nextNeedsAnswer")).toEqual(["mod+shift+u"]);
    expect(keyOf("modelPicker.toggle")).toEqual(["mod+shift+m"]);
    expect(keyOf("composer.effort")).toEqual(["mod+shift+e"]);
    expect(keyOf("thread.previous")).toEqual(["mod+shift+["]);
    expect(keyOf("thread.next")).toEqual(["mod+shift+]"]);
    expect(keyOf("bot.previous")).toEqual(["alt+arrowup"]);
    expect(keyOf("bot.next")).toEqual(["alt+arrowdown"]);
    expect(keyOf("thread.rename")).toEqual(["alt+r"]);
    expect(keyOf("thread.pin")).toEqual(["mod+shift+p"]);
    expect(keyOf("composer.stash")).toEqual(["mod+s"]);
    expect(keyOf("thread.steerQueuedMessage")).toEqual(["mod+shift+enter"]);
    expect(keyOf("thread.jump.1")).toEqual(["mod+1"]);
    expect(keyOf("thread.jump.9")).toEqual(["mod+9"]);
    // Owner 2026-12-12: Cmd+1..9 is the inner sidebar; the far-left rail moved to Cmd+Option+1..9 (Ctrl+Alt off macOS).
    for (let n = 1; n <= 9; n += 1) expect(keyOf(`rail.jump.${n}`)).toEqual([`mod+alt+${n}`]);
    // Multiplexer panes (Part 1): split, new and close in the terminal, the right panel's new and close.
    expect(keyOf("terminal.split")).toEqual(["mod+d"]);
    expect(keyOf("terminal.close")).toEqual(["mod+w"]);
    expect(keyOf("rightPanel.new")).toEqual(["mod+t"]);
    expect(keyOf("rightPanel.close")).toEqual(["mod+w"]);
    // Right panel handlers (goat2_ts_p3_right_sidebar_parity): reopen a closed view, toggle the browser.
    expect(keyOf("view.reopenClosed")).toEqual(["mod+shift+t"]);
    expect(keyOf("preview.toggle")).toEqual(["mod+shift+j"]);
  });

  it("count about 35 commands in the global core", () => {
    const core = new Set(
      DEFAULT_KEYBINDINGS.filter((rule) => !isFeatureScoped(rule.when)).map((rule) =>
        /^(thread|rail)\.jump\.\d$/.test(rule.command) ? rule.command.replace(/\d$/, "N") : rule.command,
      ),
    );
    expect(core.size).toBeGreaterThanOrEqual(30);
    // #4246 added bot.previous, bot.next, thread.rename (41); keyboard shortcuts alignment adds settings.open and shortcuts.help (43);
    // Artifacts adds artifacts.open on mod+alt+l (44); the far-left rail's rail.jump.N on mod+alt+1..9 (45).
    // #7001 adds sidebar.toggleSections on mod+alt+g (46).
    expect(core.size).toBe(46);
  });

  it("binds no other default to the rail's mod+alt+1..9 or to macOS's screenshot chords outside the usage page", () => {
    for (const rule of DEFAULT_KEYBINDINGS) {
      if (/^mod\+alt\+[1-9]$/.test(rule.key)) expect(rule.command).toMatch(/^rail\.jump\.[1-9]$/);
      if (rule.key === "mod+shift+3" || rule.key === "mod+shift+4") expect(rule.when).toBe("usagePageOpen");
    }
  });

  it("has zero conflicting default chords on macOS, Windows, and Linux", () => {
    for (const platform of ["MacIntel", "Win32", "Linux x86_64"]) {
      const rows = buildKeybindingRows(DEFAULT_RESOLVED_KEYBINDINGS, platform);
      const conflicts = rows
        .filter((row) => row.conflicts.length > 0)
        .map((row) => `${platform}:${row.command}(${row.key})->${row.conflicts.join(",")}`);
      expect(conflicts).toEqual([]);
    }
  });
});


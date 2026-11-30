// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MAX_KEYBINDINGS_COUNT, type KeybindingCommand } from "@goat/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import { resolveDailyShortcut, type DailyShortcutContext, type DailyShortcutLookup } from "../../../ui-state/shortcuts.ts";
import {
  KEYBINDINGS_STORAGE_KEY,
  __resetKeybindingsForTests,
  getCustomKeybindingRules,
  getResolvedKeybindings,
  isDefaultKeybindingCommand,
  removeLocalKeybindingRule,
  resolveCommandForKeyboardEvent,
  subscribeResolvedKeybindings,
  upsertLocalKeybindingRule,
} from "./keybindingsStore.ts";

beforeEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
});

afterEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
});

describe("keybindingsStore", () => {
  it("returns DEFAULT_RESOLVED_KEYBINDINGS when no custom rules exist", () => {
    expect(getResolvedKeybindings()).toEqual(DEFAULT_RESOLVED_KEYBINDINGS);
    expect(getCustomKeybindingRules()).toEqual([]);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(true);
    expect(isDefaultKeybindingCommand("rightPanel.toggle")).toBe(true);
  });

  it("upserts a custom shortcut, updates resolved bindings, notifies subscribers, and persists to localStorage", () => {
    const listener = vi.fn();
    const unsub = subscribeResolvedKeybindings(listener);

    const res = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+shift+s",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    expect(res.ok).toBe(true);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(false);

    // Old default no longer matches; new shortcut matches.
    expect(
      resolveCommandForKeyboardEvent(
        { key: "b", code: "KeyB", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBeNull();
    expect(
      resolveCommandForKeyboardEvent(
        { key: "s", code: "KeyS", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBe("sidebar.toggle");

    // Stored in localStorage under goat2:keybindings.v1.
    const stored = JSON.parse(localStorage.getItem(KEYBINDINGS_STORAGE_KEY) ?? "[]");
    expect(stored).toEqual([{ key: "mod+shift+s", command: "sidebar.toggle" }]);

    unsub();
  });

  it("preserves sibling defaults on first override of a multi-default command (chat.new)", () => {
    // chat.new has two defaults: mod+n and mod+shift+o (both when: "!terminalFocus").
    const res = upsertLocalKeybindingRule({
      command: "chat.new",
      key: "mod+alt+n",
      when: "!terminalFocus",
      replace: { command: "chat.new", key: "mod+n", when: "!terminalFocus" },
    });
    expect(res.ok).toBe(true);

    const chatNewBindings = getResolvedKeybindings().filter((b) => b.command === "chat.new");
    expect(chatNewBindings).toHaveLength(2);
    expect(chatNewBindings.some((b) => b.shortcut.key === "o" && b.shortcut.shiftKey && b.shortcut.modKey)).toBe(true);
    expect(chatNewBindings.some((b) => b.shortcut.key === "n" && b.shortcut.altKey && b.shortcut.modKey)).toBe(true);

    // Sibling mod+shift+o still resolves to chat.new while old mod+n no longer does.
    expect(
      resolveCommandForKeyboardEvent(
        { key: "o", code: "KeyO", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBe("chat.new");
    expect(
      resolveCommandForKeyboardEvent(
        { key: "n", code: "KeyN", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBeNull();
  });

  it("supports edit/replace without leaving stale entries, unassign with when: 'false', and reset/remove", () => {
    // Unassign sidebar.toggle
    const unassign = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+b",
      when: "false",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    expect(unassign.ok).toBe(true);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(false);
    expect(
      resolveCommandForKeyboardEvent(
        { key: "b", code: "KeyB", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBeNull();

    // Edit the unassigned row to a new key
    const edit = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+alt+s",
      replace: { command: "sidebar.toggle", key: "mod+b", when: "false" },
    });
    expect(edit.ok).toBe(true);
    expect(getCustomKeybindingRules()).toEqual([{ key: "mod+alt+s", command: "sidebar.toggle" }]);

    // Reset to default via replace
    const reset = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+b",
      replace: { command: "sidebar.toggle", key: "mod+alt+s" },
    });
    expect(reset.ok).toBe(true);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(true);

    // Remove custom rule restores default cleanly
    const remove = removeLocalKeybindingRule({ command: "sidebar.toggle", key: "mod+b" });
    expect(remove.ok).toBe(true);
    expect(getCustomKeybindingRules()).toEqual([]);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(true);
    expect(localStorage.getItem(KEYBINDINGS_STORAGE_KEY)).toBeNull();
  });

  it("rejects invalid keybinding rules with clear error messages without mutating state", () => {
    const empty = upsertLocalKeybindingRule({ command: "sidebar.toggle", key: "   " });
    expect(empty.ok).toBe(false);
    if (!empty.ok) expect(empty.error).toMatch(/empty/i);

    const badShortcut = upsertLocalKeybindingRule({ command: "sidebar.toggle", key: "mod+ctrl+" });
    expect(badShortcut.ok).toBe(false);
    if (!badShortcut.ok) expect(badShortcut.error).toMatch(/invalid keybinding/i);

    const badWhen = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+shift+s",
      when: "terminalFocus && (",
    });
    expect(badWhen.ok).toBe(false);
    if (!badWhen.ok) expect(badWhen.error).toMatch(/invalid when expression/i);

    expect(getCustomKeybindingRules()).toEqual([]);
  });

  it("enforces MAX_KEYBINDINGS_COUNT guard", () => {
    // Fill store up to MAX_KEYBINDINGS_COUNT distinct custom bindings for a single command.
    for (let i = 0; i < MAX_KEYBINDINGS_COUNT; i += 1) {
      const cmd = `script.s${i}.run` as KeybindingCommand;
      const r = upsertLocalKeybindingRule({
        command: cmd,
        key: `alt+f${(i % 12) + 1}`,
        when: `cond${i}`,
      });
      expect(r.ok).toBe(true);
    }
    expect(getCustomKeybindingRules()).toHaveLength(MAX_KEYBINDINGS_COUNT);

    const overflow = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+shift+z",
    });
    expect(overflow.ok).toBe(false);
    if (!overflow.ok) expect(overflow.error).toMatch(/maximum number of entries/i);
  });

  it("round-trips persisted rules through localStorage and skips malformed entries", () => {
    localStorage.setItem(
      KEYBINDINGS_STORAGE_KEY,
      JSON.stringify([
        { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
        { command: "not.a.real.command", key: "mod+x" },
        { command: "sidebar.toggle", key: "mod+" },
        "garbage",
      ]),
    );
    // Simulate cross-tab storage sync reload
    window.dispatchEvent(new StorageEvent("storage", { key: KEYBINDINGS_STORAGE_KEY }));

    expect(getCustomKeybindingRules()).toEqual([
      { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
    ]);
    expect(
      resolveCommandForKeyboardEvent(
        { key: "d", code: "KeyD", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBe("diff.toggle");
  });

  it("integrates live with resolveDailyShortcut for rebinds, unassigns, and Cmd+\\ fallback", () => {
    const ctx: DailyShortcutContext = {
      platform: "MacIntel",
      inTerminal: false,
      inEditable: false,
      inNonComposerInput: false,
      inContentEditable: false,
      inSideChat: false,
      inKeybindingCapture: false,
      hasOverlay: false,
      canStopTurn: false,
    };
    const lookup: DailyShortcutLookup = {
      resolveCommand: (event, context) =>
        resolveCommandForKeyboardEvent(
          {
            key: event.key,
            metaKey: event.metaKey,
            ctrlKey: event.ctrlKey,
            altKey: event.altKey,
            shiftKey: event.shiftKey,
            ...(event.code !== undefined ? { code: event.code } : {}),
          },
          context,
        ),
      isDefaultCommandBinding: (command) => isDefaultKeybindingCommand(command as KeybindingCommand),
    };

    expect(
      resolveDailyShortcut(
        { key: "\\", code: "Backslash", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
        lookup,
      ),
    ).toEqual({ type: "toggle_right_panel" });

    // Rebinding rightPanel.toggle disables Cmd+\ fallback and activates the new chord.
    expect(
      upsertLocalKeybindingRule({
        command: "rightPanel.toggle",
        key: "mod+shift+r",
        replace: { command: "rightPanel.toggle", key: "mod+alt+b" },
      }).ok,
    ).toBe(true);
    expect(
      resolveDailyShortcut(
        { key: "\\", code: "Backslash", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
        lookup,
      ),
    ).toBeNull();
    expect(
      resolveDailyShortcut(
        { key: "r", code: "KeyR", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true },
        ctx,
        lookup,
      ),
    ).toEqual({ type: "toggle_right_panel" });

    // Unassigning thread.jump.1 stops Cmd+1 from firing jump_slot.
    expect(
      resolveDailyShortcut(
        { key: "1", code: "Digit1", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
        lookup,
      ),
    ).toEqual({ type: "jump_slot", index: 0 });
    expect(
      upsertLocalKeybindingRule({
        command: "thread.jump.1",
        key: "mod+1",
        when: "false",
        replace: { command: "thread.jump.1", key: "mod+1", when: "!modelPickerOpen && isDesktop" },
      }).ok,
    ).toBe(true);
    expect(
      resolveDailyShortcut(
        { key: "1", code: "Digit1", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
        lookup,
      ),
    ).toBeNull();
  });
});

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { shortcutLabelForCommand } from "../../keybindings";
import {
  __resetKeybindingsForTests,
  getResolvedKeybindings,
  hasBlockingShortcutOverlay,
  upsertLocalKeybindingRule,
} from "./keybindingsStore.ts";
import { getSideChatShortcutLabel, sideChatKey } from "./sideChat/sideChatPort.ts";
import { shouldToggleThreadTerminalOnKeyDown, type TerminalToggleKeyEventLike } from "./V1ThreadTerminal.tsx";

const keyEvent = (
  key: string,
  patch: Partial<TerminalToggleKeyEventLike> = {},
): TerminalToggleKeyEventLike => ({
  key,
  metaKey: false,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  ...patch,
});

beforeEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
  document.body.innerHTML = "";
});

afterEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
  document.body.innerHTML = "";
});

describe("V1ThreadTerminal live keybindings (terminal.toggle)", () => {
  it("matches default Cmd+J on macOS and Ctrl+J on Linux/Windows", () => {
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true, code: "KeyJ" }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(true);

    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { ctrlKey: true, code: "KeyJ" }), {
        threadId: "t1",
        terminalOpen: true,
        terminalFocus: true,
        platform: "Linux x86_64",
      }),
    ).toBe(true);

    // No active thread -> never fires.
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true, code: "KeyJ" }), {
        threadId: null,
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(false);

    // No workspace folder -> never fires (prevents desyncing terminalOpen store state).
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true, code: "KeyJ" }), {
        threadId: "t1",
        hasWorkspaceFolder: false,
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(false);
  });

  it("honors custom terminal.toggle rebinds and unassigns from keybindingsStore immediately", () => {
    const rebound = upsertLocalKeybindingRule({
      command: "terminal.toggle",
      key: "mod+alt+t",
      replace: { command: "terminal.toggle", key: "mod+j" },
    });
    expect(rebound.ok).toBe(true);

    // Old default Cmd+J stops firing; new Cmd+Alt+T fires immediately.
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true, code: "KeyJ" }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(false);
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("†", { metaKey: true, altKey: true, code: "KeyT" }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(true);

    // Live shortcut label reflects the custom rebind too.
    const liveLabel = shortcutLabelForCommand(getResolvedKeybindings(), "terminal.toggle", {
      platform: "MacIntel",
    });
    expect(liveLabel).toContain("T");
    expect(liveLabel).not.toContain("J");

    // Unassigning terminal.toggle stops all chords.
    const unassigned = upsertLocalKeybindingRule({
      command: "terminal.toggle",
      key: "mod+alt+t",
      when: "false",
      replace: { command: "terminal.toggle", key: "mod+alt+t" },
    });
    expect(unassigned.ok).toBe(true);
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("†", { metaKey: true, altKey: true, code: "KeyT" }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(false);
  });

  it("allows Mod+J terminal.toggle during IME composition while suppressing repeat, defaultPrevented, confirm dialog, and keybinding capture", () => {
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true, code: "KeyJ", isComposing: true }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(true);
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("Process", { metaKey: true, code: "KeyJ", keyCode: 229 }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(true);
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true, repeat: true }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(false);
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true, defaultPrevented: true }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(false);
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        confirmDialogActive: true,
        platform: "MacIntel",
      }),
    ).toBe(false);

    const captureEl = document.createElement("div");
    captureEl.setAttribute("data-keybinding-capture", "true");
    const input = document.createElement("input");
    captureEl.appendChild(input);
    expect(
      shouldToggleThreadTerminalOnKeyDown(keyEvent("j", { metaKey: true, target: input }), {
        threadId: "t1",
        terminalOpen: false,
        terminalFocus: false,
        platform: "MacIntel",
      }),
    ).toBe(false);
  });

  it("suppresses capture-phase terminal.toggle and project-script overlay helper when Command Palette, Model Picker, or dialogs are open", () => {
    const cmdJ = keyEvent("j", { metaKey: true, code: "KeyJ" });
    const opts = { threadId: "t1", terminalOpen: false, terminalFocus: false, platform: "MacIntel" } as const;
    expect(hasBlockingShortcutOverlay()).toBe(false);
    expect(shouldToggleThreadTerminalOnKeyDown(cmdJ, opts)).toBe(true);

    for (const html of [
      '<div data-command-palette="true"></div>',
      '<div role="dialog"></div>',
      '<div role="alertdialog"></div>',
      '<div data-slot="dialog-popup"></div>',
      '<div data-slot="alert-dialog-popup"></div>',
      '<div data-model-panel=""></div>',
    ]) {
      document.body.innerHTML = html;
      expect(hasBlockingShortcutOverlay()).toBe(true);
      expect(shouldToggleThreadTerminalOnKeyDown(cmdJ, opts)).toBe(false);
    }

    document.body.innerHTML = "";
    expect(hasBlockingShortcutOverlay()).toBe(false);
    expect(shouldToggleThreadTerminalOnKeyDown(cmdJ, opts)).toBe(true);
  });

  it("does not treat RightPanelSheet (open or keepMounted hidden), Base UI toast notifications or a closing dialog as blocking overlays", () => {
    const cmdJ = keyEvent("j", { metaKey: true, code: "KeyJ" });
    const opts = { threadId: "t1", terminalOpen: false, terminalFocus: false, platform: "MacIntel" } as const;
    const isMac = /mac/i.test(navigator.platform);
    const mod = isMac ? { metaKey: true, ctrlKey: false } : { metaKey: false, ctrlKey: true };
    const sideToggleEvt = new KeyboardEvent("keydown", { key: "/", code: "Slash", ...mod });

    for (const nonBlockingHtml of [
      '<div data-slot="sheet-popup" role="dialog"><div data-side-chat-surface=""></div></div>',
      '<div data-slot="sheet-popup" role="dialog" hidden></div>',
      '<div hidden><div role="dialog"></div></div>',
      '<div data-slot="toast-viewport"><div role="dialog">Thread copied</div></div>',
      '<div data-slot="toast-viewport-anchored"><div data-slot="toast-popup" role="alertdialog">Saved</div></div>',
      // A Base UI dialog that was just answered stays mounted, data-closed, while its exit animation plays; a key pressed
      // then (mod+alt+S right after "Close side chat?") must still work.
      '<div data-slot="dialog-popup" role="dialog" data-closed="" data-ending-style="">Close side chat?</div>',
    ]) {
      document.body.innerHTML = nonBlockingHtml;
      expect(hasBlockingShortcutOverlay()).toBe(false);
      expect(shouldToggleThreadTerminalOnKeyDown(cmdJ, opts)).toBe(true);
      expect(sideChatKey(sideToggleEvt)).toBe("toggle");
    }

    // Genuine visible modal dialog still blocks even alongside a sheet and toast.
    document.body.innerHTML = `
      <div data-slot="sheet-popup" role="dialog"></div>
      <div data-slot="toast-viewport"><div role="dialog">Thread copied</div></div>
      <div data-slot="dialog-popup" role="dialog">Confirm</div>
    `;
    expect(hasBlockingShortcutOverlay()).toBe(true);
    expect(shouldToggleThreadTerminalOnKeyDown(cmdJ, opts)).toBe(false);
    expect(sideChatKey(sideToggleEvt)).toBeNull();
  });
});

describe("sideChatKey live keybindings", () => {
  it("honors custom sideChat.toggle rebinds, live shortcut label, and suppresses IME/overlays/capture", () => {
    const isMac = /mac/i.test(navigator.platform);
    const mod = isMac ? { metaKey: true, ctrlKey: false } : { metaKey: false, ctrlKey: true };

    const defaultEvt = new KeyboardEvent("keydown", { key: "/", code: "Slash", ...mod });
    expect(sideChatKey(defaultEvt)).toBe("toggle");
    expect(getSideChatShortcutLabel()).toContain("/");

    const rebound = upsertLocalKeybindingRule({
      command: "sideChat.toggle",
      key: "mod+shift+/",
      when: "!terminalFocus",
      replace: { command: "sideChat.toggle", key: "mod+/", when: "!terminalFocus" },
    });
    expect(rebound.ok).toBe(true);

    // Old chord stops firing; new chord fires and live label updates.
    expect(sideChatKey(defaultEvt)).toBeNull();
    const newEvt = new KeyboardEvent("keydown", { key: "?", code: "Slash", shiftKey: true, ...mod });
    expect(sideChatKey(newEvt)).toBe("toggle");
    expect(getSideChatShortcutLabel()).toMatch(/⇧|Shift/);

    // Mod chords survive IME isComposing; plain Shift+Escape stays suppressed during IME composition.
    const composingModEvt = new KeyboardEvent("keydown", { key: "?", code: "Slash", shiftKey: true, isComposing: true, ...mod });
    expect(sideChatKey(composingModEvt)).toBe("toggle");
    const composingEscEvt = new KeyboardEvent("keydown", { key: "Escape", shiftKey: true, isComposing: true });
    expect(sideChatKey(composingEscEvt)).toBeNull();

    // Command Palette and dialog overlays suppress sideChatKey.
    document.body.innerHTML = '<div data-command-palette="true"></div>';
    expect(sideChatKey(newEvt)).toBeNull();
    document.body.innerHTML = '<div role="dialog"></div>';
    expect(sideChatKey(newEvt)).toBeNull();
    document.body.innerHTML = "";

    // Capture target suppresses sideChatKey.
    const capture = document.createElement("div");
    capture.setAttribute("data-keybinding-capture", "true");
    const targetEvt = new KeyboardEvent("keydown", { key: "?", code: "Slash", shiftKey: true, ...mod });
    Object.defineProperty(targetEvt, "target", { value: capture });
    expect(sideChatKey(targetEvt)).toBeNull();
  });
});

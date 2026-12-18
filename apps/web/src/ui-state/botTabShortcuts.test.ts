// @vitest-environment jsdom
// #6310: the botTab.* keybindings resolve only while the bot chat (Workspace's [data-bot-chat-column]) has focus, with
// the platform's mod key; elsewhere the same keys keep the right panel, the thread list and Reopen Closed Tab.
import { describe, expect, it } from "vitest";
import { resolveDailyShortcut, type DailyShortcutContext, type ShortcutKeyEventLike } from "./shortcuts.ts";
import { liveDailyShortcutLookup } from "./v1ShortcutsDispatch.ts";

const macCtx = (patch: Partial<DailyShortcutContext> = {}): DailyShortcutContext => ({
  platform: "MacIntel",
  inTerminal: false,
  inEditable: false,
  inNonComposerInput: false,
  inContentEditable: false,
  inSideChat: false,
  inKeybindingCapture: false,
  hasOverlay: false,
  canStopTurn: false,
  ...patch,
});

const keyEvent = (key: string, patch: Partial<ShortcutKeyEventLike> = {}): ShortcutKeyEventLike => ({
  key,
  metaKey: false,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  ...patch,
});

describe("bot chat tab shortcuts", () => {
  it("maps the bot chat tab keys only while the bot chat has focus, per platform (#6310)", () => {
    document.body.innerHTML = '<div data-bot-chat-column><div data-bot-chat-tabs role="tablist"></div><div contenteditable="true" id="composer"></div></div><aside id="panel"><button id="panel-button"></button></aside>';
    const inChat = document.getElementById("composer")!;
    const inPanel = document.getElementById("panel-button")!;
    const live = (platform: string, key: string, target: Element, patch: Partial<ShortcutKeyEventLike> = {}) =>
      resolveDailyShortcut(keyEvent(key, { target, ...patch }), macCtx({ platform, inEditable: true, inContentEditable: true }), liveDailyShortcutLookup);
    try {
      for (const [platform, mod] of [["Win32", { ctrlKey: true }], ["Linux x86_64", { ctrlKey: true }], ["MacIntel", { metaKey: true }]] as const) {
        expect(live(platform, "w", inChat, { code: "KeyW", ...mod })).toEqual({ type: "bot_tab", command: "close" });
        expect(live(platform, "w", inPanel, { code: "KeyW", ...mod })).toEqual({ type: "close_active" });
        expect(live(platform, "t", inChat, { code: "KeyT", ...mod })).toEqual({ type: "bot_tab", command: "new" });
        expect(live(platform, "T", inChat, { code: "KeyT", shiftKey: true, ...mod })).toEqual({ type: "bot_tab", command: "reopen" });
        expect(live(platform, "T", inPanel, { code: "KeyT", shiftKey: true, ...mod })).toEqual({ type: "reopen_closed_view" });
        expect(live(platform, "}", inChat, { code: "BracketRight", shiftKey: true, ...mod })).toEqual({ type: "bot_tab", command: "next" });
        expect(live(platform, "{", inChat, { code: "BracketLeft", shiftKey: true, ...mod })).toEqual({ type: "bot_tab", command: "previous" });
        expect(live(platform, "}", inPanel, { code: "BracketRight", shiftKey: true, ...mod })).toEqual({ type: "next_thread" });
        // Ctrl+Tab is Ctrl on every platform (Cmd+Tab is macOS's app switcher).
        expect(live(platform, "Tab", inChat, { code: "Tab", ctrlKey: true })).toEqual({ type: "bot_tab", command: "next" });
        expect(live(platform, "Tab", inChat, { code: "Tab", ctrlKey: true, shiftKey: true })).toEqual({ type: "bot_tab", command: "previous" });
        expect(live(platform, "Tab", inPanel, { code: "Tab", ctrlKey: true })).toBeNull();
        expect(live(platform, "F2", inChat, { code: "F2" })).toEqual({ type: "bot_tab", command: "rename" });
        expect(live(platform, "F2", inPanel, { code: "F2" })).toBeNull();
        expect(live(platform, "r", inChat, { code: "KeyR", altKey: true })).toEqual({ type: "rename_thread" });
      }
      // macOS Ctrl+W stays the text field's own key in the bot composer.
      expect(live("MacIntel", "w", inChat, { code: "KeyW", ctrlKey: true })).toBeNull();
      // A click on the transcript text leaves focus on the body: the shown bot chat still owns the tab keys.
      expect(live("Win32", "w", document.body, { code: "KeyW", ctrlKey: true })).toEqual({ type: "bot_tab", command: "close" });
      // Dialogs and the terminal keep them.
      expect(resolveDailyShortcut(keyEvent("w", { target: inChat, code: "KeyW", ctrlKey: true }), macCtx({ platform: "Win32", hasOverlay: true }), liveDailyShortcutLookup)).toBeNull();
    } finally {
      document.body.innerHTML = "";
    }
  });

  it("leaves the tab keys global in a bot chat without a tab bar, and follows a loading Hub chat's tab bar", () => {
    const win = (key: string, target: Element, patch: Partial<ShortcutKeyEventLike> = {}) =>
      resolveDailyShortcut(keyEvent(key, { target, ctrlKey: true, ...patch }), macCtx({ platform: "Win32", inEditable: true }), liveDailyShortcutLookup);
    try {
      document.body.innerHTML = '<div data-bot-chat-column><textarea id="composer"></textarea></div>';
      expect(win("w", document.getElementById("composer")!, { code: "KeyW" })).toEqual({ type: "close_active" });
      expect(win("t", document.getElementById("composer")!, { code: "KeyT" })).toBeNull();
      // A Hub chat still loading shows its tab bar outside the chat column.
      document.body.innerHTML = '<main><div data-bot-chat-tabs role="tablist"><div role="tab" tabindex="0" id="tab"></div></div><div role="status"></div></main>';
      expect(win("w", document.getElementById("tab")!, { code: "KeyW" })).toEqual({ type: "bot_tab", command: "close" });
    } finally {
      document.body.innerHTML = "";
    }
  });
});

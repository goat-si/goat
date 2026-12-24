import { EVENT_CODE_SHORTCUT_KEYS, parseKeybindingShortcut } from "@goat2/client/keybinding-shortcut";
import { US_MAC_OPTION_GLYPH_LETTERS } from "./keybindingOptionGlyphs.ts";
import {
  type KeybindingRule,
  type KeybindingShortcut,
  type KeybindingWhenNode,
  MAX_KEYBINDINGS_COUNT,
  MAX_WHEN_EXPRESSION_DEPTH,
  MODEL_PICKER_JUMP_KEYBINDING_COMMANDS,
  RAIL_JUMP_KEYBINDING_COMMANDS,
  type ResolvedKeybindingRule,
  type ResolvedKeybindingsConfig,
  THREAD_JUMP_KEYBINDING_COMMANDS,
} from "@goat2/contracts";

export interface ShortcutEventLike {
  getModifierState?: (key: "AltGraph") => boolean;
  type?: string;
  code?: string;
  key: string;
  repeat?: boolean;
  metaKey: boolean;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

export interface ShortcutModifierStateLike {
  metaKey: boolean;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

// Moved to @goat2/client (Cut 2B) with the shortcut parser; v1 callers keep this path.
export { EVENT_CODE_SHORTCUT_KEYS };

export const US_SHIFTED_TO_UNSHIFTED_KEYS: ReadonlyMap<string, string> = new Map([
  ["!", "1"],
  ["@", "2"],
  ["#", "3"],
  ["$", "4"],
  ["%", "5"],
  ["^", "6"],
  ["&", "7"],
  ["*", "8"],
  ["(", "9"],
  [")", "0"],
  ["~", "`"],
  ["_", "-"],
  ["+", "="],
  ["{", "["],
  ["}", "]"],
  ["|", "\\"],
  [":", ";"],
  ['"', "'"],
  ["<", ","],
  [">", "."],
  ["?", "/"],
]);

export function isMacPlatform(platform: string): boolean {
  return /mac|iphone|ipad|ipod/i.test(platform);
}

export function normalizeEventKey(key: string): string {
  const normalized = key.toLowerCase();
  if (normalized === "esc") return "escape";
  return normalized;
}

export type ShortcutKeyboardLayoutMap = Pick<ReadonlyMap<string, string>, "get">;

export function shortcutKeyFromEvent(
  event: Pick<ShortcutEventLike, "key" | "code" | "shiftKey" | "altKey">,
  keyboardLayoutMap?: ShortcutKeyboardLayoutMap,
): string {
  const layoutKey = normalizeEventKey(event.key);
  if (/^[a-z]$/.test(layoutKey)) return layoutKey;
  const mappedKey = event.code ? keyboardLayoutMap?.get(event.code)?.toLowerCase() : undefined;
  if (mappedKey && /^[a-z]$/.test(mappedKey)) return mappedKey;
  const usOptionLetter = event.altKey ? US_MAC_OPTION_GLYPH_LETTERS.get(event.key) : undefined;
  if (usOptionLetter && event.code === `Key${usOptionLetter.toUpperCase()}`) return usOptionLetter;
  if (layoutKey === "+" && !event.shiftKey && !event.altKey && !event.code?.startsWith("Digit"))
    return layoutKey;
  const physicalKey = event.code ? EVENT_CODE_SHORTCUT_KEYS[event.code] : undefined;
  return physicalKey ?? layoutKey;
}

export function resolveEventKeys(
  event: ShortcutEventLike,
  keyboardLayoutMap?: ShortcutKeyboardLayoutMap,
): Set<string> {
  const layoutKey = normalizeEventKey(event.key);
  const keys = new Set([layoutKey]);
  const letterCode = event.code?.match(/^Key([A-Z])$/)?.[1];
  const shortcutKey = shortcutKeyFromEvent(event, keyboardLayoutMap);
  if (letterCode && !/^[a-z]$/.test(shortcutKey)) {
    keys.add(letterCode.toLowerCase());
  }
  keys.add(shortcutKey);
  keys.add(shortcutKeyFromEvent(event));
  return keys;
}

export function matchesKeybindingShortcutModifiers(
  event: ShortcutModifierStateLike,
  shortcut: KeybindingShortcut,
  platform: string,
): boolean {
  const useMetaForMod = isMacPlatform(platform);
  const expectedMeta = shortcut.metaKey || (shortcut.modKey && useMetaForMod);
  const expectedCtrl = shortcut.ctrlKey || (shortcut.modKey && !useMetaForMod);
  return (
    event.metaKey === expectedMeta &&
    event.ctrlKey === expectedCtrl &&
    event.shiftKey === shortcut.shiftKey &&
    event.altKey === shortcut.altKey
  );
}

export function matchesKeybindingShortcut(
  event: ShortcutEventLike,
  shortcut: KeybindingShortcut,
  platform: string,
  keyboardLayoutMap?: ShortcutKeyboardLayoutMap,
): boolean {
  if (
    !isMacPlatform(platform) &&
    event.getModifierState?.("AltGraph") &&
    !/^[a-z0-9]$/i.test(event.key)
  )
    return false;
  if (!matchesKeybindingShortcutModifiers(event, shortcut, platform)) return false;
  return resolveEventKeys(
    event,
    isMacPlatform(platform) && event.altKey ? keyboardLayoutMap : undefined,
  ).has(shortcut.key);
}

type WhenToken =
  | { type: "identifier"; value: string }
  | { type: "not" }
  | { type: "and" }
  | { type: "or" }
  | { type: "lparen" }
  | { type: "rparen" };

// GOAT 2 adaptation (P6-K): GOAT 1's default set less the rules GOAT 2 has no handler for (Notes, the theme
// editor, the thread panel toggle, queued-message edit, send-and-new, next GOAT bot ask,
// branch picker, copy PR number, thread undo). Each dropped rule and its GOAT 1
// line is listed in docs/lanes/goat2_p6_keyboard.md; a person can still bind those commands in keybindings.json.
export const DEFAULT_KEYBINDINGS: ReadonlyArray<KeybindingRule> = [
  { key: "mod+b", command: "sidebar.toggle" },
  { key: "mod+alt+u", command: "sidebar.toggleActivity" },
  // #7001: folds or opens every top-level sidebar section. mod+alt+s starts a side chat.
  { key: "mod+alt+g", command: "sidebar.toggleSections", when: "!terminalFocus" },
  { key: "mod+[", command: "navigation.back", when: "!terminalFocus" },
  { key: "mod+]", command: "navigation.forward", when: "!terminalFocus" },
  { key: "mod+j", command: "terminal.toggle" },
  { key: "f6", command: "workspace.focusNext" },
  { key: "shift+f6", command: "workspace.focusPrevious" },
  { key: "mod+f6", command: "workspace.focusNext" },
  { key: "mod+shift+f6", command: "workspace.focusPrevious" },
  { key: "mod+alt+b", command: "rightPanel.toggle" },
  { key: "mod+/", command: "sideChat.toggle", when: "!terminalFocus" },
  { key: "mod+t", command: "rightPanel.new", when: "rightPanelOpen && !terminalFocus" },
  { key: "mod+d", command: "terminal.split", when: "terminalFocus" },
  { key: "mod+shift+d", command: "terminal.splitVertical", when: "terminalFocus" },
  { key: "mod+n", command: "terminal.new", when: "terminalFocus" },
  { key: "mod+w", command: "terminal.close", when: "terminalFocus" },
  { key: "mod+w", command: "rightPanel.close", when: "!terminalFocus" },
  // #6310: the bot chat reopens its own closed chat tab on this key (botTab.reopen below); this rule never acted there.
  { key: "mod+shift+t", command: "view.reopenClosed", when: "!botChatFocus" },
  { key: "mod+d", command: "diff.toggle", when: "!terminalFocus" },
  { key: "mod+shift+j", command: "preview.toggle" },
  { key: "mod+r", command: "preview.refresh", when: "previewFocus" },
  { key: "mod+l", command: "preview.focusUrl", when: "previewFocus" },
  { key: "mod+f", command: "preview.find", when: "isDesktop && previewFocus" },
  { key: "mod+=", command: "preview.zoomIn", when: "previewFocus" },
  { key: "mod++", command: "preview.zoomIn", when: "previewFocus" },
  { key: "mod+-", command: "preview.zoomOut", when: "previewFocus" },
  { key: "mod+0", command: "preview.resetZoom", when: "previewFocus" },
  { key: "mod+k", command: "commandPalette.toggle", when: "!terminalFocus" },
  { key: "mod+p", command: "filePicker.toggle", when: "!terminalFocus" },
  // VS Code's and Zed's explorer pair. JetBrains' mod+shift+c is thread.copyReference here.
  { key: "mod+alt+c", command: "files.copyPath", when: "fileViewFocus && !editableFocus" },
  {
    key: "mod+alt+shift+c",
    command: "files.copyRelativePath",
    when: "fileViewFocus && !editableFocus",
  },
  // Tree-only keys. The tree's own arrows, Home/End, Enter/Space and selection keys stay built in.
  { key: "pagedown", command: "files.pageDown", when: "fileTreeFocus && !editableFocus" },
  { key: "pageup", command: "files.pageUp", when: "fileTreeFocus && !editableFocus" },
  { key: "mod+arrowdown", command: "files.open", when: "fileTreeFocus && !editableFocus" },
  {
    key: "alt+arrowright",
    command: "files.expandRecursive",
    when: "fileTreeFocus && !editableFocus",
  },
  {
    key: "alt+arrowleft",
    command: "files.collapseRecursive",
    when: "fileTreeFocus && !editableFocus",
  },
  { key: "mod+arrowright", command: "files.expandAll", when: "fileTreeFocus && !editableFocus" },
  { key: "mod+arrowleft", command: "files.collapseAll", when: "fileTreeFocus && !editableFocus" },
  // Shares mod+f with chat.find, whose !previewFocus never holds in the right panel's file views.
  { key: "mod+f", command: "files.find", when: "fileViewFocus" },
  // Cmd+L stays the browser's address bar and preview.focusUrl; Ctrl+G matches VS Code and Zed.
  { key: "ctrl+g", command: "files.goToLine", when: "fileViewFocus" },
  {
    key: "mod+alt+r",
    command: "files.revealInFileManager",
    when: "fileViewFocus && !editableFocus",
  },
  // JetBrains' Synchronize key; mod+r reloads the app.
  { key: "mod+alt+y", command: "files.refresh", when: "fileViewFocus && !editableFocus" },
  // mod+shift+e (VS Code's Explorer focus) is composer.effort here.
  { key: "mod+alt+e", command: "files.toggleFocus", when: "fileViewFocus" },
  { key: "mod+shift+f", command: "projectSearch.toggle", when: "!terminalFocus" },
  { key: "mod+,", command: "settings.open", when: "!terminalFocus" },
  { key: "mod+shift+/", command: "shortcuts.help", when: "!terminalFocus" },
  { key: "mod+u", command: "usage.open", when: "!terminalFocus" },
  // GOAT 2: the Artifacts Studio. mod+shift+a stays composer.mode.
  { key: "mod+alt+l", command: "artifacts.open", when: "!terminalFocus" },
  { key: "mod+shift+u", command: "workspace.nextNeedsAnswer", when: "!terminalFocus" },
  { key: "mod+alt+a", command: "theme.select", when: "!terminalFocus" },
  { key: "mod+alt+shift+a", command: "appearance.cycle", when: "!terminalFocus" },
  { key: "mod+s", command: "composer.stash", when: "!terminalFocus" },
  { key: "mod+shift+enter", command: "thread.steerQueuedMessage", when: "!terminalFocus" },
  { key: "mod+enter", command: "composer.sendAlternate", when: "composerFocus && turnRunning" },
  {
    key: "mod+enter",
    command: "composer.sendBackground",
    when: "composerFocus && draftThreadRoute",
  },
  {
    key: "mod+alt+enter",
    command: "composer.sendBackground",
    when: "composerFocus && draftThreadRoute",
  },
  { key: "mod+n", command: "chat.new", when: "!terminalFocus" },
  { key: "mod+shift+o", command: "chat.new", when: "!terminalFocus" },
  { key: "mod+shift+n", command: "chat.newLocal", when: "!terminalFocus" },
  { key: "mod+alt+n", command: "chat.newWithoutProject", when: "!terminalFocus" },
  { key: "mod+f", command: "chat.find", when: "!terminalFocus && !previewFocus" },
  { key: "mod+shift+m", command: "modelPicker.toggle", when: "!terminalFocus" },
  { key: "mod+shift+h", command: "composer.host", when: "!terminalFocus" },
  { key: "mod+shift+e", command: "composer.effort", when: "!terminalFocus" },
  { key: "mod+shift+a", command: "composer.mode", when: "!terminalFocus" },
  { key: "mod+shift+x", command: "composer.workspace", when: "!terminalFocus" },
  { key: "mod+shift+arrowup", command: "modelPicker.previousProvider", when: "modelPickerOpen" },
  { key: "mod+shift+arrowdown", command: "modelPicker.nextProvider", when: "modelPickerOpen" },
  { key: "mod+o", command: "editor.openFavorite" },
  // #6310: in the bot chat these keys switch its chat tabs (botTab.previous / botTab.next below); the thread list
  // never moved from the bot view.
  { key: "mod+shift+[", command: "thread.previous", when: "!botChatFocus" },
  { key: "mod+shift+]", command: "thread.next", when: "!botChatFocus" },
  { key: "alt+arrowup", command: "bot.previous", when: "!terminalFocus" },
  { key: "alt+arrowdown", command: "bot.next", when: "!terminalFocus" },
  { key: "alt+r", command: "thread.rename", when: "!terminalFocus" },
  { key: "mod+shift+c", command: "thread.copyReference", when: "!terminalFocus" },
  { key: "mod+shift+s", command: "thread.settle", when: "!terminalFocus" },
  { key: "mod+shift+p", command: "thread.pin", when: "!terminalFocus" },
  // #6310: the bot chat's tabs. While the bot chat (its tab bar, transcript or composer) has focus, the browser and
  // editor tab keys act on its chat tabs; they come after rightPanel.new, rightPanel.close, view.reopenClosed and
  // thread.previous/next so they win there, and those keep the keys everywhere else. Ctrl+Tab is Ctrl on macOS too
  // (Cmd+Tab is the app switcher). Alt+R (thread.rename) renames the showing tab through the rename dialog.
  { key: "mod+t", command: "botTab.new", when: "botChatFocus" },
  { key: "mod+w", command: "botTab.close", when: "botChatFocus" },
  { key: "mod+shift+t", command: "botTab.reopen", when: "botChatFocus" },
  { key: "f2", command: "botTab.rename", when: "botChatFocus" },
  { key: "ctrl+tab", command: "botTab.next", when: "botChatFocus" },
  { key: "ctrl+shift+tab", command: "botTab.previous", when: "botChatFocus" },
  { key: "mod+shift+]", command: "botTab.next", when: "botChatFocus" },
  { key: "mod+shift+[", command: "botTab.previous", when: "botChatFocus" },
  ...THREAD_JUMP_KEYBINDING_COMMANDS.map((command, index) => ({
    key: `mod+${index + 1}`,
    command,
    when: "!modelPickerOpen && isDesktop",
  })),
  ...MODEL_PICKER_JUMP_KEYBINDING_COMMANDS.map((command, index) => ({
    key: `mod+${index + 1}`,
    command,
    when: "modelPickerOpen && isDesktop",
  })),
  // GOAT 2: Cmd+1..9 belongs to the inner sidebar (thread.jump above); the far-left rail takes Cmd+Option+1..9
  // (Ctrl+Alt+1..9 off macOS). Free in every default here, in the multiplexer and the desktop menu; macOS keeps
  // Cmd+Shift+3/4 for screenshots and Ctrl+1..9 for Mission Control desktops, and AltGr characters never match
  // (matchesKeybindingShortcut).
  // A focused terminal keeps Ctrl+Alt+digit (TUI bindings on Linux and Windows), as with the other mod+alt defaults.
  ...RAIL_JUMP_KEYBINDING_COMMANDS.map((command, index) => ({
    key: `mod+alt+${index + 1}`,
    command,
    when: "!terminalFocus",
  })),
  { key: "c", command: "usage.cost", when: "usagePageOpen" },
  { key: "t", command: "usage.tokens", when: "usagePageOpen" },
  { key: "l", command: "usage.limits", when: "usagePageOpen" },
  { key: "mod+shift+1", command: "usage.period.day", when: "usagePageOpen" },
  { key: "mod+shift+2", command: "usage.period.week", when: "usagePageOpen" },
  { key: "mod+shift+3", command: "usage.period.month", when: "usagePageOpen" },
  { key: "mod+shift+4", command: "usage.period.quarter", when: "usagePageOpen" },
];

// Moved to @goat2/client (Cut 2B): the web seam imports it from there; v1 callers keep this path.
export { parseKeybindingShortcut };

function tokenizeWhenExpression(expression: string): WhenToken[] | null {
  const tokens: WhenToken[] = [];
  let index = 0;

  while (index < expression.length) {
    const current = expression[index];
    if (!current) break;

    if (/\s/.test(current)) {
      index += 1;
      continue;
    }
    if (expression.startsWith("&&", index)) {
      tokens.push({ type: "and" });
      index += 2;
      continue;
    }
    if (expression.startsWith("||", index)) {
      tokens.push({ type: "or" });
      index += 2;
      continue;
    }
    if (current === "!") {
      tokens.push({ type: "not" });
      index += 1;
      continue;
    }
    if (current === "(") {
      tokens.push({ type: "lparen" });
      index += 1;
      continue;
    }
    if (current === ")") {
      tokens.push({ type: "rparen" });
      index += 1;
      continue;
    }

    const identifier = /^[A-Za-z_][A-Za-z0-9_.-]*/.exec(expression.slice(index));
    if (!identifier) {
      return null;
    }
    tokens.push({ type: "identifier", value: identifier[0] });
    index += identifier[0].length;
  }

  return tokens;
}

export function parseKeybindingWhenExpression(expression: string): KeybindingWhenNode | null {
  const tokens = tokenizeWhenExpression(expression);
  if (!tokens || tokens.length === 0) return null;
  let index = 0;

  const parsePrimary = (depth: number): KeybindingWhenNode | null => {
    if (depth > MAX_WHEN_EXPRESSION_DEPTH) {
      return null;
    }
    const token = tokens[index];
    if (!token) return null;

    if (token.type === "identifier") {
      index += 1;
      return { type: "identifier", name: token.value };
    }

    if (token.type === "lparen") {
      index += 1;
      const expressionNode = parseOr(depth + 1);
      const closeToken = tokens[index];
      if (!expressionNode || !closeToken || closeToken.type !== "rparen") {
        return null;
      }
      index += 1;
      return expressionNode;
    }

    return null;
  };

  const parseUnary = (depth: number): KeybindingWhenNode | null => {
    let notCount = 0;
    while (tokens[index]?.type === "not") {
      index += 1;
      notCount += 1;
      if (notCount > MAX_WHEN_EXPRESSION_DEPTH) {
        return null;
      }
    }

    let node = parsePrimary(depth);
    if (!node) return null;

    while (notCount > 0) {
      node = { type: "not", node };
      notCount -= 1;
    }

    return node;
  };

  const parseAnd = (depth: number): KeybindingWhenNode | null => {
    let left = parseUnary(depth);
    if (!left) return null;

    while (tokens[index]?.type === "and") {
      index += 1;
      const right = parseUnary(depth);
      if (!right) return null;
      left = { type: "and", left, right };
    }

    return left;
  };

  const parseOr = (depth: number): KeybindingWhenNode | null => {
    let left = parseAnd(depth);
    if (!left) return null;

    while (tokens[index]?.type === "or") {
      index += 1;
      const right = parseAnd(depth);
      if (!right) return null;
      left = { type: "or", left, right };
    }

    return left;
  };

  const ast = parseOr(0);
  if (!ast || index !== tokens.length) return null;
  return ast;
}

export function compileResolvedKeybindingRule(rule: KeybindingRule): ResolvedKeybindingRule | null {
  const shortcut = parseKeybindingShortcut(rule.key);
  if (!shortcut) return null;

  if (rule.when !== undefined) {
    const whenAst = parseKeybindingWhenExpression(rule.when);
    if (!whenAst) return null;
    return {
      command: rule.command,
      shortcut,
      whenAst,
    };
  }

  return {
    command: rule.command,
    shortcut,
  };
}

export function compileResolvedKeybindingsConfig(
  config: ReadonlyArray<KeybindingRule>,
): ResolvedKeybindingsConfig {
  const compiled: ResolvedKeybindingRule[] = [];
  for (const rule of config) {
    const result = compileResolvedKeybindingRule(rule);
    if (result) {
      compiled.push(result);
    }
  }
  return compiled.slice(-MAX_KEYBINDINGS_COUNT);
}

export const DEFAULT_RESOLVED_KEYBINDINGS = compileResolvedKeybindingsConfig(DEFAULT_KEYBINDINGS);

export function mergeWithDefaultKeybindings(
  custom: ResolvedKeybindingsConfig,
): ResolvedKeybindingsConfig {
  if (custom.length === 0) {
    return [...DEFAULT_RESOLVED_KEYBINDINGS];
  }

  const overriddenCommands = new Set(custom.map((binding) => binding.command));
  const retainedDefaults = DEFAULT_RESOLVED_KEYBINDINGS.filter(
    (binding) => !overriddenCommands.has(binding.command),
  );
  const merged = [...retainedDefaults, ...custom];

  if (merged.length <= MAX_KEYBINDINGS_COUNT) {
    return merged;
  }

  return merged.slice(-MAX_KEYBINDINGS_COUNT);
}

// Essential daily keyboard shortcuts for GOAT 2 (matching GOAT v1 DEFAULT_KEYBINDINGS in packages/shared/src/keybindings.ts).
// Pure resolver + DOM guard helpers so every shortcut and IME/input/modal guard is directly unit-tested.
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { cardSnoozed } from "../host/cardSnooze.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { isThreadUnread, type ReadMarks } from "../threads/readState.ts";
import { dispatchPreviewAction } from "../uiHelpersEntry.ts";
import { isImeComposingEvent } from "./ime.ts";
import { ESCAPE_OWNER_SELECTOR, isNonBlockingOverlay } from "./escapeStack.ts";
import { BOT_TAB_COMMAND_OF, type BotTabCommand } from "./botTabCommands.ts";
import { matchSplitPickerChord } from "../split/paneChords.ts";

export type DailyShortcutAction =
  | { readonly type: "open_command_palette" }
  | { readonly type: "toggle_sidebar" }
  | { readonly type: "toggle_sidebar_activity" }
  | { readonly type: "toggle_sidebar_sections" }
  | { readonly type: "new_thread" }
  | { readonly type: "jump_slot"; readonly index: number }
  | { readonly type: "jump_rail"; readonly index: number }
  | { readonly type: "toggle_diff" }
  | { readonly type: "toggle_right_panel" }
  | { readonly type: "maximize_right_panel" }
  | { readonly type: "open_split_thread" }
  | { readonly type: "workspace_focus"; readonly direction: 1 | -1 }
  | { readonly type: "toggle_browser" }
  | { readonly type: "reopen_closed_view" }
  | { readonly type: "close_active" }
  | { readonly type: "stop_turn" }
  | { readonly type: "toggle_model_picker" }
  | { readonly type: "toggle_persistence" }
  | { readonly type: "previous_thread" }
  | { readonly type: "next_thread" }
  | { readonly type: "previous_bot" | "next_bot" | "rename_thread" }
  | { readonly type: "jump_bot"; readonly index: number }
  | { readonly type: "bot_tab"; readonly command: BotTabCommand }
  | { readonly type: "toggle_pin_thread" }
  | { readonly type: "toggle_settle_thread" }
  | { readonly type: "copy_thread_reference" }
  | { readonly type: "open_favorite_editor" }
  | { readonly type: "open_settings" }
  | { readonly type: "toggle_shortcuts_help" }
  | { readonly type: "navigate_history"; readonly direction: "back" | "forward" }
  | { readonly type: "open_usage" } | { readonly type: "open_artifacts" }
  | { readonly type: "open_inbox" }
  | { readonly type: "next_needs_answer" }
  | { readonly type: "open_composer_control"; readonly command: ComposerControlCommand }
  | { readonly type: "cycle_composer_host" }
  | { readonly type: "steer_queued_message" };

/** Composer controls a shortcut opens (GOAT 1 composerShortcuts.ts openControl @ 916b5ccc1b2). */
export type ComposerControlCommand = "composer.host" | "composer.effort" | "composer.mode" | "composer.workspace";
const COMPOSER_CONTROL_COMMANDS: ReadonlySet<string> = new Set<ComposerControlCommand>([
  "composer.host",
  "composer.effort",
  "composer.mode",
  "composer.workspace",
]);

export interface ShortcutKeyEventLike {
  readonly key: string;
  readonly code?: string | undefined;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly defaultPrevented?: boolean | undefined;
  readonly repeat?: boolean | undefined;
  readonly isComposing?: boolean | undefined;
  readonly keyCode?: number | undefined;
  readonly target?: EventTarget | null | undefined;
  readonly getModifierState?: ((key: "AltGraph") => boolean) | undefined;
}

export interface DailyShortcutContext {
  readonly platform: string;
  readonly inTerminal: boolean;
  readonly inEditable: boolean;
  readonly inNonComposerInput: boolean;
  readonly inContentEditable: boolean;
  readonly inSideChat: boolean;
  readonly inBrowserSurface?: boolean | undefined;
  readonly inKeybindingCapture: boolean;
  readonly hasOverlay: boolean;
  readonly modelPickerOpen?: boolean | undefined;
  readonly shortcutsHelpOpen?: boolean | undefined;
  readonly commandPaletteOpen?: boolean | undefined;
  readonly hasOtherOverlay?: boolean | undefined;
  readonly inExpandedCombobox?: boolean | undefined;
  readonly canStopTurn: boolean;
}

export interface DailyShortcutLookup {
  readonly resolveCommand: (
    event: ShortcutKeyEventLike,
    context: {
      readonly platform: string;
      readonly terminalFocus: boolean;
      readonly editableFocus?: boolean | undefined;
      readonly modelPickerOpen?: boolean | undefined;
    },
  ) => string | null;
  readonly isDefaultCommandBinding?: ((command: string) => boolean) | undefined;
  /**
   * Commands bound to this event's key without Cmd/Ctrl/Alt, when clauses not evaluated, read without touching the
   * DOM (the live keybindings index). Without it the plain-typing fast path asks resolveCommand in every focus context.
   */
  readonly unmodifiedKeyCommands?: ((event: ShortcutKeyEventLike) => ReadonlyArray<string>) | undefined;
}

export function isMacPlatform(platform: string): boolean {
  return /mac|iphone|ipad|ipod/i.test(platform);
}

function currentPlatform(): string {
  return typeof navigator === "undefined" ? "" : navigator.platform;
}

// Whether resolveDailyShortcut turns a lookup command into an action at all: asked of the resolver itself (no focus,
// no overlay, a running turn), so the answer follows its switch. Commands it ignores (usage.cost on the plain c key,
// files.pageDown) can never make a plain key a daily shortcut.
const PROBE_EVENT: ShortcutKeyEventLike = { key: "", metaKey: false, ctrlKey: false, altKey: false, shiftKey: false };
const PROBE_CONTEXT: DailyShortcutContext = {
  platform: "", inTerminal: false, inEditable: false, inNonComposerInput: false, inContentEditable: false,
  inSideChat: false, inBrowserSurface: false, inKeybindingCapture: false, hasOverlay: false, modelPickerOpen: false,
  shortcutsHelpOpen: false, hasOtherOverlay: false, inExpandedCombobox: false, canStopTurn: true,
};
const dailyCommandCache = new Map<string, boolean>();
export function isDailyShortcutCommand(command: string): boolean {
  let daily = dailyCommandCache.get(command);
  if (daily === undefined) {
    daily = resolveDailyShortcut(PROBE_EVENT, PROBE_CONTEXT, { resolveCommand: () => command }) !== null;
    dailyCommandCache.set(command, daily);
  }
  return daily;
}

/**
 * Cheap pre-check for the window keydown path: false only when resolveDailyShortcut cannot return an action for this
 * event whatever the DOM looks like, so plain typing (letters, Space, Backspace, Hangul) skips the store snapshot and
 * readDomShortcutContext's closest() walks and document-wide overlay query. Cmd/Ctrl/Alt chords, Escape and ? always
 * pass. Any other key passes only when the lookup binds it to a daily command (a user's bare-key binding, the default
 * F6), found through the lookup's cached unmodifiedKeyCommands index.
 */
export function mayMatchDailyShortcutEvent(
  event: ShortcutKeyEventLike,
  lookup?: DailyShortcutLookup,
  platform: string = currentPlatform(),
): boolean {
  if (event.defaultPrevented || event.repeat) return false;
  if (event.metaKey || event.ctrlKey || event.altKey) return true;
  if (event.key === "Escape" || event.key === "Esc" || event.key === "?") return true;
  if (!lookup) return false;
  if (lookup.unmodifiedKeyCommands) {
    for (const command of lookup.unmodifiedKeyCommands(event)) {
      if (isDailyShortcutCommand(command)) return true;
    }
    return false;
  }
  // Without the index (forwarded menu commands, test lookups) ask every focus context resolveDailyShortcut can pass
  // (modelPickerOpen undefined reads as false), so a bare key whose when clause holds in any of them still passes.
  for (let bits = 0; bits < 8; bits += 1) {
    const command = lookup.resolveCommand(event, {
      platform,
      terminalFocus: (bits & 1) !== 0,
      editableFocus: (bits & 2) !== 0,
      modelPickerOpen: (bits & 4) !== 0,
    });
    if (command !== null && isDailyShortcutCommand(command)) return true;
  }
  return false;
}

/** A Cmd/Ctrl shortcut as this platform writes it: "⌘U" on macOS, "Ctrl+U" on Windows and Linux. */
export function modShortcutLabel(key: string, platform: string = currentPlatform()): string {
  return isMacPlatform(platform) || platform === "" ? `⌘${key}` : `Ctrl+${key}`;
}

/** Resolves a keyboard event into a daily GOAT 2 shortcut action, or null if guarded/unmatched. */
export function resolveDailyShortcut(
  event: ShortcutKeyEventLike,
  ctx: DailyShortcutContext,
  lookup?: DailyShortcutLookup,
): DailyShortcutAction | null {
  if (event.defaultPrevented || event.repeat) return null;
  const mac = isMacPlatform(ctx.platform);
  // Never fire plain/non-command keys during IME composition (CJK / dead keys);
  // Cmd/Ctrl command chords remain active even when a Korean/CJK syllable is mid-composition.
  if (!event.metaKey && !event.ctrlKey && isImeComposingEvent(event)) return null;
  if (ctx.inKeybindingCapture) return null;

  const key = event.key.toLowerCase();
  const mod = mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;

  // Escape stops the active running turn only when no modifiers, modal/popover, terminal, side-chat, or non-composer input holds it.
  if (
    (key === "escape" || key === "esc") &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.shiftKey
  ) {
    if (!ctx.canStopTurn || ctx.hasOverlay || ctx.inTerminal || ctx.inSideChat || ctx.inNonComposerInput) return null;
    return { type: "stop_turn" };
  }

  const canToggleModelPicker = !ctx.inTerminal && !ctx.hasOtherOverlay && !ctx.shortcutsHelpOpen && !ctx.commandPaletteOpen && (!ctx.hasOverlay || ctx.modelPickerOpen === true);
  const canToggleShortcutsHelp = !ctx.inTerminal && !ctx.hasOtherOverlay && !ctx.modelPickerOpen && !ctx.commandPaletteOpen && (!ctx.hasOverlay || ctx.shortcutsHelpOpen === true);
  const canToggleCommandPalette = !ctx.hasOtherOverlay && !ctx.modelPickerOpen && !ctx.shortcutsHelpOpen && (!ctx.hasOverlay || ctx.commandPaletteOpen === true);

  const persistence = mod && event.altKey && !event.shiftKey && (event.code === "KeyP" || key === "p") &&
    !event.getModifierState?.("AltGraph") && !isImeComposingEvent(event) && !ctx.hasOverlay &&
    !ctx.inTerminal && !ctx.inBrowserSurface && !ctx.inNonComposerInput && !ctx.inExpandedCombobox &&
    Boolean((event.target as Element | null)?.closest?.("[data-thread-main]"));
  if (lookup) {
    const command = lookup.resolveCommand(event, {
      platform: ctx.platform,
      terminalFocus: ctx.inTerminal,
      editableFocus: ctx.inEditable,
      ...(ctx.modelPickerOpen !== undefined ? { modelPickerOpen: ctx.modelPickerOpen } : {}),
    });
    if (command !== null) {
      switch (command) {
        case "commandPalette.toggle":
          return canToggleCommandPalette ? { type: "open_command_palette" } : null;
        case "sidebar.toggle": {
          if (ctx.hasOverlay || (event.ctrlKey && ctx.inTerminal)) return null;
          const isBareModB = mod && !event.shiftKey && !event.altKey && (key === "b" || event.code === "KeyB");
          if (ctx.inContentEditable && isBareModB) return null;
          return { type: "toggle_sidebar" };
        }
        case "sidebar.toggleActivity":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "toggle_sidebar_activity" };
        case "sidebar.toggleSections": return ctx.hasOverlay || ctx.inTerminal ? null : { type: "toggle_sidebar_sections" };
        case "navigation.back":
        case "navigation.forward":
          if (ctx.hasOverlay || ctx.inTerminal || ctx.inBrowserSurface) return null;
          return { type: "navigate_history", direction: command === "navigation.back" ? "back" : "forward" };
        case "chat.new":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "new_thread" };
        case "diff.toggle":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "toggle_diff" };
        case "rightPanel.toggle":
          return ctx.hasOverlay ? null : { type: "toggle_right_panel" };
        case "rightPanel.toggleMaximized":
          if (ctx.hasOverlay) return null;
          return { type: "maximize_right_panel" };
        case "workspace.focusNext":
        case "workspace.focusPrevious":
          if (ctx.hasOverlay) return null;
          return { type: "workspace_focus", direction: command === "workspace.focusNext" ? 1 : -1 };
        case "rightPanel.close":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "close_active" };
        // GOAT 1 chatRouteCommands.ts:118 (preview.toggle, Cmd+Shift+J) and ReopenClosedViewShortcut.tsx:198-224
        // (view.reopenClosed, Cmd+Shift+T; v1 skips it while the command palette is open).
        case "preview.toggle":
          if (ctx.hasOverlay) return null;
          return { type: "toggle_browser" };
        case "view.reopenClosed":
          if (ctx.hasOverlay) return null;
          return { type: "reopen_closed_view" };
        case "modelPicker.toggle":
          if (!canToggleModelPicker) return null;
          return { type: "toggle_model_picker" };
        case "thread.previous":
          if (ctx.hasOverlay) return null;
          return { type: "previous_thread" };
        case "thread.next":
          if (ctx.hasOverlay) return null;
          return { type: "next_thread" };
        case "bot.previous":
        case "bot.next":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: command === "bot.previous" ? "previous_bot" : "next_bot" };
        case "thread.rename":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "rename_thread" };
        case "botTab.new":
        case "botTab.close":
        case "botTab.rename":
        case "botTab.next":
        case "botTab.previous":
        case "botTab.reopen":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "bot_tab", command: BOT_TAB_COMMAND_OF[command] };
        case "thread.pin":
          if (ctx.hasOverlay || ctx.inTerminal || ctx.inExpandedCombobox) return null;
          return { type: "toggle_pin_thread" };
        case "thread.settle":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "toggle_settle_thread" };
        case "thread.copyReference":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "copy_thread_reference" };
        case "editor.openFavorite":
          if (ctx.hasOverlay || (event.ctrlKey && ctx.inTerminal)) return null;
          return { type: "open_favorite_editor" };
        case "settings.open":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "open_settings" };
        case "shortcuts.help":
          if (!canToggleShortcutsHelp) return null;
          return { type: "toggle_shortcuts_help" };
        case "thread.stop":
          if (!ctx.canStopTurn || ctx.hasOverlay || ctx.inTerminal || ctx.inSideChat || ctx.inNonComposerInput) return null;
          return { type: "stop_turn" };
        case "usage.open": return ctx.hasOverlay || ctx.inTerminal ? null : { type: "open_usage" };
        case "artifacts.open": return ctx.hasOverlay || ctx.inTerminal ? null : { type: "open_artifacts" };
        case "inbox.open": return ctx.hasOverlay || ctx.inTerminal ? null : { type: "open_inbox" };
        case "workspace.nextNeedsAnswer":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "next_needs_answer" };
        case "thread.steerQueuedMessage":
          // A side chat's queue is not the active thread's: never steer the main thread from there.
          if (ctx.hasOverlay || ctx.inTerminal || ctx.inSideChat) return null;
          return { type: "steer_queued_message" };
        case "composer.cycleHost":
          if (ctx.hasOverlay || ctx.inTerminal || ctx.inSideChat) return null;
          return { type: "cycle_composer_host" };
        default: {
          if (COMPOSER_CONTROL_COMMANDS.has(command)) {
            if (ctx.hasOverlay || ctx.inTerminal) return null;
            return { type: "open_composer_control", command: command as ComposerControlCommand };
          }
          const jumpMatch = /^thread\.jump\.([1-9])$/.exec(command);
          if (jumpMatch) {
            if (ctx.hasOverlay) return null;
            return { type: "jump_slot", index: Number(jumpMatch[1]) - 1 };
          }
          const railJump = /^rail\.jump\.([1-9])$/.exec(command);
          if (railJump) {
            if (ctx.hasOverlay) return null;
            return { type: "jump_rail", index: Number(railJump[1]) - 1 };
          }
          const botJump = /^bot\.jump\.([1-9])$/.exec(command);
          if (botJump) {
            if (ctx.hasOverlay || ctx.inTerminal) return null;
            return { type: "jump_bot", index: Number(botJump[1]) - 1 };
          }
          return null;
        }
      }
    }
    if (persistence) return { type: "toggle_persistence" };
    // Cmd+Option+Backslash opens the bot home's split thread picker, unless the person bound the chord to something else.
    if (!ctx.hasOverlay && !(event.ctrlKey && ctx.inTerminal) && matchSplitPickerChord(event, ctx.platform)) return { type: "open_split_thread" };
    // Preserve Cmd+\ convenience fallback for rightPanel.toggle while its binding is unchanged.
    if (
      !ctx.hasOverlay &&
      mod && !event.shiftKey && !event.altKey && !(event.ctrlKey && ctx.inTerminal) &&
      (key === "\\" || event.code === "Backslash") &&
      (lookup.isDefaultCommandBinding?.("rightPanel.toggle") ?? false)
    ) {
      return { type: "toggle_right_panel" };
    }
    return null;
  }

  if (!mod) return null;
  if (persistence) return { type: "toggle_persistence" };

  // Cmd+Alt+B -> toggle right panel (v1 rightPanel.toggle); Cmd+Alt+U -> toggle Activity/Projects sidebar view;
  // Cmd+Alt+1..9 (Ctrl+Alt+1..9 off macOS) -> the far-left rail's Nth destination.
  if (event.altKey) {
    if (!event.shiftKey && (key === "b" || event.code === "KeyB")) return ctx.hasOverlay ? null : { type: "toggle_right_panel" };
    if (!event.shiftKey && (key === "u" || event.code === "KeyU")) {
      if (ctx.hasOverlay || ctx.inTerminal) return null;
      return { type: "toggle_sidebar_activity" };
    }
    const altGraph = !mac && event.getModifierState?.("AltGraph") === true;
    const railDigit = event.shiftKey || altGraph ? null : /^Digit([1-9])$/.exec(event.code ?? "");
    if (railDigit) {
      if (ctx.hasOverlay || ctx.inTerminal) return null;
      return { type: "jump_rail", index: Number(railDigit[1]) - 1 };
    }
    return null;
  }

  // Shift+Mod daily shortcuts (v1 DEFAULT_KEYBINDINGS).
  if (event.shiftKey) {
    if (key === "[" || key === "{" || event.code === "BracketLeft") {
      if (ctx.hasOverlay) return null;
      return { type: "previous_thread" };
    }
    if (key === "]" || key === "}" || event.code === "BracketRight") {
      if (ctx.hasOverlay) return null;
      return { type: "next_thread" };
    }
    if (key === "m" || event.code === "KeyM") {
      if (!canToggleModelPicker) return null;
      return { type: "toggle_model_picker" };
    }
    if (key === "p" || event.code === "KeyP") {
      if (ctx.hasOverlay || ctx.inTerminal || ctx.inExpandedCombobox) return null;
      return { type: "toggle_pin_thread" };
    }
    if (key === "s" || event.code === "KeyS") {
      if (ctx.hasOverlay || ctx.inTerminal) return null;
      return { type: "toggle_settle_thread" };
    }
    if (key === "c" || event.code === "KeyC") {
      if (ctx.hasOverlay || ctx.inTerminal) return null;
      return { type: "copy_thread_reference" };
    }
    if (key === "/" || key === "?" || event.code === "Slash") {
      if (!canToggleShortcutsHelp) return null;
      return { type: "toggle_shortcuts_help" };
    }
    return null;
  }

  // Cmd+K (macOS) / Ctrl+K (Windows/Linux) -> open/toggle command palette globally, gated when another overlay is active.
  if (key === "k" || event.code === "KeyK") {
    return canToggleCommandPalette ? { type: "open_command_palette" } : null;
  }

  // Cmd+B -> toggle main sidebar (skip overlays, contenteditable rich text bold, and Windows/Linux terminal Ctrl+B).
  if (key === "b" || event.code === "KeyB") {
    if (ctx.hasOverlay || ctx.inContentEditable || (event.ctrlKey && ctx.inTerminal)) return null;
    return { type: "toggle_sidebar" };
  }

  // Cmd+\ -> toggle right panel (skip overlays and Windows/Linux terminal Ctrl+\ SIGQUIT).
  if (key === "\\" || event.code === "Backslash") {
    if (ctx.hasOverlay || (event.ctrlKey && ctx.inTerminal)) return null;
    return { type: "toggle_right_panel" };
  }

  // Cmd+O -> open active thread/project workspace in favorite editor (v1 editor.openFavorite).
  if (key === "o" || event.code === "KeyO") {
    if (ctx.hasOverlay || (event.ctrlKey && ctx.inTerminal)) return null;
    return { type: "open_favorite_editor" };
  }

  // Cmd+1..9 -> the Nth item of the inner sidebar (Spaces and threads in Threads, bots in Bots, the list of any other
  // mode); never the far-left rail. Guarded while a modal/overlay is open.
  const digitMatch = /^Digit([1-9])$/.exec(event.code ?? "") ?? /^([1-9])$/.exec(key);
  if (digitMatch) {
    if (ctx.hasOverlay) return null;
    return { type: "jump_slot", index: Number(digitMatch[1]) - 1 };
  }

  // Terminal owns Cmd+N, Cmd+D, Cmd+W while focused.
  if (ctx.inTerminal) return null;

  // Cmd+N -> new thread (v1 chat.new; guarded while modal/confirm dialog is open).
  if (key === "n" || event.code === "KeyN") {
    if (ctx.hasOverlay) return null;
    return { type: "new_thread" };
  }

  // Cmd+D -> toggle diff/changes pane (v1 diff.toggle; guarded while modal/overlay is open).
  if (key === "d" || event.code === "KeyD") {
    return ctx.hasOverlay ? null : { type: "toggle_diff" };
  }

  // Cmd+W -> close active closable tab/panel without closing the app window (guarded while modal/confirm dialog is open).
  if (key === "w" || event.code === "KeyW") {
    if (ctx.hasOverlay) return null;
    return { type: "close_active" };
  }

  // Cmd+[ / Cmd+] -> navigation history back / forward (yield to focused browser surface & overlays).
  if (key === "[" || event.code === "BracketLeft") {
    if (ctx.hasOverlay || ctx.inBrowserSurface) return null;
    return { type: "navigate_history", direction: "back" };
  }
  if (key === "]" || event.code === "BracketRight") {
    if (ctx.hasOverlay || ctx.inBrowserSurface) return null;
    return { type: "navigate_history", direction: "forward" };
  }

  // Cmd+, (macOS) / Ctrl+, (Windows/Linux) -> open Settings (guarded while overlay or terminal is focused).
  if (key === "," || event.code === "Comma") {
    if (ctx.hasOverlay) return null;
    return { type: "open_settings" };
  }

  // Cmd+U (macOS) / Ctrl+U (Windows/Linux) -> toggle Usage screen (guarded while overlay or terminal is focused).
  if (key === "u" || event.code === "KeyU") {
    if (ctx.hasOverlay) return null;
    return { type: "open_usage" };
  }

  return null;
}

// The Escape stack's tier 2 and 3 owners (escapeStack.ts) plus the overlays that hold the app's other shortcuts.
const MODAL_OR_POPOVER_SELECTOR = [
  ESCAPE_OWNER_SELECTOR,
  '[data-sidebar-overlay="true"]',
  '[data-right-panel-overlay="true"]',
  "[data-rail-search]",
  '[data-thread-details-panel="popover"]',
].join(",");

const TERMINAL_SELECTOR = "[data-terminal-surface], .xterm, [data-ghostty-terminal], [data-terminal-focus]";

export function readDomShortcutContext(
  event: Pick<ShortcutKeyEventLike, "target">,
  opts: {
    readonly confirmDialogActive: boolean;
    readonly canStopTurn: boolean;
    readonly platform?: string;
    readonly doc?: Document | null;
  },
): DailyShortcutContext {
  const doc = opts.doc ?? (typeof document !== "undefined" ? document : null);
  const target =
    event.target && typeof (event.target as Element).closest === "function"
      ? (event.target as HTMLElement)
      : doc?.activeElement instanceof HTMLElement
        ? doc.activeElement
        : null;
  const tag = target?.tagName?.toUpperCase() ?? "";
  const inContentEditable = Boolean(target?.isContentEditable || target?.closest?.('[contenteditable="true"]'));
  const inEditable = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || inContentEditable;
  const isMainComposer =
    (tag === "TEXTAREA" && target?.classList?.contains("goat2-input") === true) ||
    (inContentEditable && Boolean(target?.closest?.('.goat2-input, [data-goat2-composer-editor="true"]'))) ||
    Boolean(target?.closest?.('[data-goat2-composer-editor="true"]'));
  const inNonComposerInput = inEditable && !isMainComposer;
  const inSideChat = Boolean(target?.closest?.("[data-side-chat-surface]"));
  const inBrowserSurface = Boolean(
    tag === "WEBVIEW" || target?.closest?.("[data-goat2-browser-tab], [data-browser-surface-overlay]"),
  );
  const inTerminal = Boolean(target?.closest?.(TERMINAL_SELECTOR));
  const inKeybindingCapture = Boolean(target?.closest?.("[data-keybinding-capture]"));
  const inExpandedCombobox = Boolean(target?.closest?.('[role="combobox"][aria-expanded="true"]'));
  let modelPickerOpen = false, shortcutsHelpOpen = false, commandPaletteOpen = false;
  let hasOtherOverlay = opts.confirmDialogActive;
  const classifyOverlay = (el: Element) => {
    if (typeof el.hasAttribute === "function" && el.hasAttribute("data-model-panel")) {
      modelPickerOpen = true;
    } else if (
      (typeof el.hasAttribute === "function" && el.hasAttribute("data-shortcuts-cheatsheet")) ||
      (typeof el.closest === "function" && el.closest("[data-shortcuts-cheatsheet]") !== null)
    ) {
      shortcutsHelpOpen = true;
    } else if (
      typeof el.getAttribute === "function" &&
      (el.getAttribute("data-command-palette") === "true" || el.getAttribute("data-slot") === "command-dialog-popup")
    ) {
      commandPaletteOpen = true;
    } else {
      hasOtherOverlay = true;
    }
  };
  if (doc && typeof doc.querySelectorAll === "function") {
    for (const el of doc.querySelectorAll(MODAL_OR_POPOVER_SELECTOR)) if (!isNonBlockingOverlay(el)) classifyOverlay(el);
  } else if (doc && typeof doc.querySelector === "function") {
    const found = doc.querySelector(MODAL_OR_POPOVER_SELECTOR);
    if (found && !isNonBlockingOverlay(found)) classifyOverlay(found);
  }
  const hasOverlay = hasOtherOverlay || modelPickerOpen || shortcutsHelpOpen || commandPaletteOpen;
  const platform = opts.platform ?? (typeof navigator !== "undefined" ? navigator.platform : "");
  return {
    platform, inTerminal, inEditable, inNonComposerInput, inContentEditable, inSideChat, inBrowserSurface,
    inKeybindingCapture, hasOverlay, modelPickerOpen, shortcutsHelpOpen, commandPaletteOpen, hasOtherOverlay,
    inExpandedCombobox, canStopTurn: opts.canStopTurn,
  };
}

const ACTIVE_PREVIEW_SELECTOR =
  '[data-preview-view][data-goat2-browser-tab]:not([data-goat2-browser-tab="new"])';

/** True when a loaded, visible browser preview tab is mounted in the document. */
export function hasActiveBrowserPreview(doc?: Document | null): boolean {
  const targetDoc = doc ?? (typeof document !== "undefined" ? document : null);
  if (!targetDoc) return false;
  const isVisiblePreview = (el: Element): boolean => {
    if (typeof el.hasAttribute === "function" && el.hasAttribute("hidden")) return false;
    if (typeof el.closest === "function" && el.closest("[hidden]") !== null) return false;
    return true;
  };
  if (typeof targetDoc.querySelectorAll === "function") {
    for (const el of targetDoc.querySelectorAll(ACTIVE_PREVIEW_SELECTOR)) {
      if (isVisiblePreview(el)) return true;
    }
    return false;
  }
  if (typeof targetDoc.querySelector === "function") {
    const found = targetDoc.querySelector(ACTIVE_PREVIEW_SELECTOR);
    return found !== null && isVisiblePreview(found);
  }
  return false;
}

/** True when a keyboard event should trigger in-page find for an active browser preview tab. */
export function isPreviewFindShortcut(
  event: ShortcutKeyEventLike,
  ctx: DailyShortcutContext & { readonly hasActivePreview?: boolean | undefined },
): boolean {
  if (event.defaultPrevented || event.repeat) return false;
  if (isImeComposingEvent(event)) return false;
  if (ctx.inKeybindingCapture || ctx.hasOverlay || ctx.inTerminal) return false;
  if (!ctx.hasActivePreview) return false;
  const key = event.key.toLowerCase();
  const mac = isMacPlatform(ctx.platform);
  const mod = mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  return mod && !event.shiftKey && !event.altKey && (key === "f" || event.code === "KeyF");
}

/** Dispatches in-page browser preview find on Mod+F when a preview tab is active. */
export function handlePreviewFindShortcut(
  event: ShortcutKeyEventLike & { preventDefault(): void },
  opts?: {
    readonly confirmDialogActive?: boolean | undefined;
    readonly hasActivePreview?: boolean | undefined;
    readonly platform?: string | undefined;
    readonly doc?: Document | null | undefined;
    readonly dispatch?: ((action: "find") => void) | undefined;
  },
): boolean {
  const doc = opts?.doc ?? (typeof document !== "undefined" ? document : null);
  const hasActivePreview = opts?.hasActivePreview ?? hasActiveBrowserPreview(doc);
  const ctx = readDomShortcutContext(event, {
    confirmDialogActive: opts?.confirmDialogActive ?? false,
    canStopTurn: false,
    ...(opts?.platform !== undefined ? { platform: opts.platform } : {}),
    doc,
  });
  if (!isPreviewFindShortcut(event, { ...ctx, hasActivePreview })) return false;
  event.preventDefault();
  (opts?.dispatch ?? dispatchPreviewAction)("find");
  return true;
}

/**
 * Resolves the previous or next visible thread ID without wrapping (adapted from GOAT 1
 * apps/web/src/components/Sidebar.logic.ts:1222-1244 @916b5ccc1b2).
 */
export function resolveAdjacentThreadId(input: {
  readonly threadIds: ReadonlyArray<string>;
  readonly currentThreadId: string | null;
  readonly direction: "previous" | "next";
}): string | null {
  const { currentThreadId, direction, threadIds } = input;
  if (threadIds.length === 0) return null;
  if (currentThreadId === null) {
    return direction === "previous" ? (threadIds.at(-1) ?? null) : (threadIds[0] ?? null);
  }
  const currentIndex = threadIds.indexOf(currentThreadId);
  if (currentIndex === -1) return null;
  if (direction === "previous") {
    return currentIndex > 0 ? (threadIds[currentIndex - 1] ?? null) : null;
  }
  return currentIndex < threadIds.length - 1 ? (threadIds[currentIndex + 1] ?? null) : null;
}

// The sidebar thread order readers live beside the other Cmd+1..9 slot readers (sidebarJump.ts).
export { hasMountedSidebarThreadList, visibleSidebarThreadIds } from "./sidebarJump.ts";

const PIN_ORDER_DIGITS = "abcdefghijklmnopqrstuvwxyz";
const LEADING_ORDER_TIER = "0";

function isValidPinOrderKey(key: string): boolean {
  const body = key.startsWith(LEADING_ORDER_TIER) ? key.slice(LEADING_ORDER_TIER.length) : key;
  if (body.length === 0) return false;
  for (const char of body) {
    if (!PIN_ORDER_DIGITS.includes(char)) return false;
  }
  return body.at(-1) !== PIN_ORDER_DIGITS[0];
}

function pinOrderMidpointFromStart(b: string): string {
  if (b !== "") {
    let n = 0;
    while (b.charAt(n) === PIN_ORDER_DIGITS[0]) n += 1;
    if (n > 0) return b.slice(0, n) + pinOrderMidpointFromStart(b.slice(n));
  }
  const digitB = b === "" ? PIN_ORDER_DIGITS.length : PIN_ORDER_DIGITS.indexOf(b.charAt(0));
  if (digitB > 1) return PIN_ORDER_DIGITS.charAt(Math.round(digitB / 2));
  if (b.length > 1) return b.charAt(0);
  return PIN_ORDER_DIGITS.charAt(0) + pinOrderMidpointFromStart("");
}

/** v1 topOfPinnedRunOrderKey (hooks/threadPinOrder.ts) over the pinned threads' existing keys. */
export function topOfPinnedRunOrderKey(keys: ReadonlyArray<string | null | undefined>): string | null {
  let firstKey: string | null = null;
  for (const key of keys) {
    if (key == null) continue;
    if (firstKey === null || key < firstKey) firstKey = key;
  }
  const b = firstKey ?? "";
  if (b !== "" && !isValidPinOrderKey(b)) return null;
  if (b.startsWith(LEADING_ORDER_TIER)) {
    return LEADING_ORDER_TIER + pinOrderMidpointFromStart(b.slice(LEADING_ORDER_TIER.length));
  }
  return pinOrderMidpointFromStart(b);
}

const SIDEBAR_SCOPE_STORAGE_KEY = "goat2:sidebar:project-scope";
const CLIENT_SETTINGS_STORAGE_KEY = "goat2:v1-client-settings";
const GOAT2_LOCAL_ENV_ID = "goat2-local";

function readPersistedScopeKeys(): ReadonlyArray<string> {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return [];
    const raw = window.localStorage.getItem(SIDEBAR_SCOPE_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((item): item is string => typeof item === "string" && item.trim().length > 0);
  } catch {
    return [];
  }
}

interface StoredSidebarPrefs {
  readonly sortOrder: "updated_at" | "created_at";
  readonly groupingMode: "repository" | "repository_path" | "separate";
  readonly groupingOverrides: Readonly<Record<string, "repository" | "repository_path" | "separate">>;
}

function isGroupingMode(value: unknown): value is StoredSidebarPrefs["groupingMode"] {
  return value === "repository" || value === "repository_path" || value === "separate";
}

function readStoredSidebarPrefs(): StoredSidebarPrefs {
  const defaults: StoredSidebarPrefs = {
    sortOrder: "updated_at",
    groupingMode: "repository",
    groupingOverrides: {},
  };
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return defaults;
    const raw = window.localStorage.getItem(CLIENT_SETTINGS_STORAGE_KEY);
    if (!raw) return defaults;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return defaults;
    const rec = parsed as Record<string, unknown>;
    const sortOrder = rec.sidebarThreadSortOrder === "created_at" ? "created_at" : "updated_at";
    const groupingMode = isGroupingMode(rec.sidebarProjectGroupingMode)
      ? rec.sidebarProjectGroupingMode
      : "repository";
    const overrides: Record<string, StoredSidebarPrefs["groupingMode"]> = {};
    if (typeof rec.sidebarProjectGroupingOverrides === "object" && rec.sidebarProjectGroupingOverrides !== null) {
      for (const [k, v] of Object.entries(rec.sidebarProjectGroupingOverrides as Record<string, unknown>)) {
        if (isGroupingMode(v)) overrides[k] = v;
      }
    }
    return { sortOrder, groupingMode, groupingOverrides: overrides };
  } catch {
    return defaults;
  }
}

function normalizeProjectPath(path: string): string {
  const trimmed = path.trim();
  if (trimmed.length <= 1) return trimmed;
  return trimmed.replace(/[\\/]+$/, "");
}

function resolveLogicalProjectKey(project: Project, prefs: StoredSidebarPrefs): string {
  const normalizedRoot = normalizeProjectPath(project.workspaceRoot);
  const physicalKey = `${GOAT2_LOCAL_ENV_ID}:${normalizedRoot}`;
  const mode = prefs.groupingOverrides[physicalKey] ?? prefs.groupingMode;
  if (mode === "separate") return physicalKey;
  const repoKey =
    project.repositoryIdentity?.origin?.canonicalKey ??
    project.repositoryIdentity?.canonicalKey ??
    null;
  if (!repoKey || repoKey.includes("\0")) return physicalKey;
  if (mode === "repository") return repoKey;
  const repoRoot = project.repositoryIdentity?.rootPath
    ? normalizeProjectPath(project.repositoryIdentity.rootPath)
    : null;
  if (!repoRoot || normalizedRoot === repoRoot) return repoKey;
  const sep = repoRoot.includes("\\") ? "\\" : "/";
  const prefix = repoRoot.endsWith(sep) ? repoRoot : `${repoRoot}${sep}`;
  if (!normalizedRoot.startsWith(prefix)) return repoKey;
  const rel = normalizedRoot.slice(prefix.length).replaceAll("\\", "/");
  return rel.length === 0 ? repoKey : `${repoKey}::${rel}`;
}

function resolveScopedProjectIds(
  projects: ReadonlyArray<Project>,
  scopeKeys: ReadonlyArray<string>,
  prefs: StoredSidebarPrefs,
): ReadonlySet<string> | null {
  if (scopeKeys.length === 0 || projects.length === 0) return null;
  const wanted = new Set(scopeKeys);
  const matched = new Set<string>();
  for (const project of projects) {
    if (project.archivedAt || project.deletedAt) continue;
    const normalizedRoot = normalizeProjectPath(project.workspaceRoot);
    const physicalKey = `${GOAT2_LOCAL_ENV_ID}:${normalizedRoot}`;
    const logicalKey = resolveLogicalProjectKey(project, prefs);
    if (
      wanted.has(logicalKey) ||
      wanted.has(physicalKey) ||
      wanted.has(project.id) ||
      wanted.has(`${GOAT2_LOCAL_ENV_ID}:${project.id}`)
    ) {
      matched.add(project.id);
    }
  }
  return matched.size > 0 ? matched : null;
}

function parseTimestampMs(iso: string | null | undefined): number {
  if (!iso) return Number.NEGATIVE_INFINITY;
  const parsed = Date.parse(iso);
  return Number.isFinite(parsed) ? parsed : Number.NEGATIVE_INFINITY;
}

function isSidebarEligibleCard(card: ThreadCard): boolean {
  return card.kind !== "bot" && card.archivedAt === null && !card.sideChatOf;
}

function isLaunchedWorkerChild(
  card: ThreadCard,
  cards: Readonly<Record<string, ThreadCard>>,
): boolean {
  if (card.parent === null || card.kind !== "worker") return false;
  if (card.botId !== null && card.botId !== undefined) return false;
  return cards[threadKey(card.parent.threadId, card.machine)]?.kind !== "bot";
}

function rootIdOf(
  threadId: string | null,
  cards: Readonly<Record<string, ThreadCard>>,
): string | null {
  if (!threadId) return null;
  let current: ThreadCard | undefined = cards[threadId];
  if (!current) return threadId;
  const seen = new Set<string>();
  while (current.parent && !seen.has(current.id)) {
    const parent: ThreadCard | undefined = cards[threadKey(current.parent.threadId, current.machine)];
    if (!parent || !isSidebarEligibleCard(parent)) break;
    seen.add(current.id);
    current = parent;
  }
  return threadKey(current.id, current.machine);
}

export interface DeriveSidebarThreadIdsInput {
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly projects?: ReadonlyArray<Project> | undefined;
  readonly activeThreadId: string | null;
  readonly foldOpen?: boolean | undefined;
  readonly snoozedOpen?: boolean | undefined;
  readonly scopeKeys?: ReadonlyArray<string> | undefined;
  readonly sortOrder?: "updated_at" | "created_at" | undefined;
  readonly readMarks?: ReadMarks | undefined;
  readonly nowMs?: number | undefined;
}

/**
 * Derives ordered visible sidebar thread IDs directly from live cards + persisted scope/sort settings
 * when the sidebar is collapsed (`ThreadSidebarList` unmounted), keeping Cmd+Shift+[/] and Cmd+1..9 working.
 */
export function deriveSidebarThreadIds(input: DeriveSidebarThreadIdsInput): string[] {
  const nowMs = input.nowMs ?? Date.now();
  const prefs = readStoredSidebarPrefs();
  const sortOrder = input.sortOrder ?? prefs.sortOrder;
  const scopeKeys = input.scopeKeys ?? readPersistedScopeKeys();
  const scopedProjectIds = resolveScopedProjectIds(input.projects ?? [], scopeKeys, prefs);
  const foldOpen = input.foldOpen ?? false;
  const snoozedOpen = input.snoozedOpen ?? false;
  const activeRootId = rootIdOf(input.activeThreadId, input.cards);

  const hasLocalReadTracking =
    input.readMarks !== undefined &&
    (input.readMarks.hostReadState ||
      Object.keys(input.readMarks.positions).length > 0 ||
      Object.keys(input.readMarks.firstSeen).length > 0);

  const eligible = Object.values(input.cards).filter(isSidebarEligibleCard);
  const eligibleById = new Map(eligible.map((card) => [threadKey(card.id, card.machine), card] as const));

  // Track child attention (needsYou) rolled up to root ancestors, matching ThreadSidebarList's Priority lift.
  const childAttentionRoots = new Set<string>();
  const roots: ThreadCard[] = [];
  for (const card of eligible) {
    const isFenced = card.fenced != null || card.workspace?.preparation === "failed";
    if (card.parent !== null) {
      const ancestorId = rootIdOf(threadKey(card.id, card.machine), input.cards);
      if (!isFenced && card.needsYou !== null && ancestorId !== null && ancestorId !== threadKey(card.id, card.machine)) {
        childAttentionRoots.add(ancestorId);
      }
      // Subagents never get top-level rows; launched workers fold under their parent when parent is eligible.
      if (!isLaunchedWorkerChild(card, input.cards) || eligibleById.has(threadKey(card.parent.threadId, card.machine))) {
        continue;
      }
    }
    roots.push(card);
  }

  const rankOf = new Map<string, 0 | 1 | 2>();
  const priority: ThreadCard[] = [];
  const pinned: ThreadCard[] = [];
  const snoozed: ThreadCard[] = [];
  const settled: ThreadCard[] = [];

  for (const card of roots) {
    const isFenced = card.fenced != null || card.workspace?.preparation === "failed";
    const status = isFenced ? "failed" : card.status;
    const hasAttention = (!isFenced && card.needsYou !== null) || childAttentionRoots.has(threadKey(card.id, card.machine));
    const isWorking = status === "running" || status === "queued" || status === "needs_you";
    const isActiveWork = hasAttention || isWorking;

    if (
      scopedProjectIds !== null &&
      !isActiveWork &&
      (card.projectId === null || !scopedProjectIds.has(card.projectId))
    ) {
      continue;
    }

    const unread =
      hasLocalReadTracking && input.readMarks
        ? isThreadUnread(card, input.activeThreadId, input.readMarks)
        : card.unread === true;
    const ownRank: 0 | 1 | 2 | null = hasAttention ? 0 : isWorking ? 1 : unread ? 2 : null;
    const isSnoozed = cardSnoozed(card, nowMs);
    const rank = isSnoozed ? null : ownRank;
    const isPinned = card.pinnedAt != null;
    const isSettled = !isPinned && !isSnoozed && (card.settledOverride === "settled" || rank === null);

    if (rank !== null) rankOf.set(threadKey(card.id, card.machine), rank);
    if (isSnoozed) snoozed.push(card);
    else if (rank !== null) priority.push(card);
    else if (isSettled) settled.push(card);
    else if (isPinned) pinned.push(card);
    else settled.push(card);
  }

  priority.sort((a, b) => {
    const rankDiff = (rankOf.get(threadKey(a.id, a.machine)) ?? 2) - (rankOf.get(threadKey(b.id, b.machine)) ?? 2);
    if (rankDiff !== 0) return rankDiff;
    const aPrompt = Math.max(parseTimestampMs(a.createdAt ?? a.updatedAt), parseTimestampMs(a.latestUserMessageAt));
    const bPrompt = Math.max(parseTimestampMs(b.createdAt ?? b.updatedAt), parseTimestampMs(b.latestUserMessageAt));
    if (bPrompt !== aPrompt) return bPrompt - aPrompt;
    return a.id.localeCompare(b.id);
  });

  const keyedPins = pinned
    .filter((card) => card.pinOrderKey != null)
    .sort((a, b) => {
      const aKey = a.pinOrderKey ?? "";
      const bKey = b.pinOrderKey ?? "";
      return (aKey < bKey ? -1 : aKey > bKey ? 1 : 0) || a.id.localeCompare(b.id);
    });
  const keylessPins = pinned
    .filter((card) => card.pinOrderKey == null)
    .sort((a, b) => {
      const diff = parseTimestampMs(b.createdAt ?? b.updatedAt) - parseTimestampMs(a.createdAt ?? a.updatedAt);
      return diff || a.id.localeCompare(b.id);
    });
  const sortedPins = [...keyedPins, ...keylessPins];

  snoozed.sort((a, b) => {
    const aWake = a.snoozedUntil ? Date.parse(a.snoozedUntil) : Number.POSITIVE_INFINITY;
    const bWake = b.snoozedUntil ? Date.parse(b.snoozedUntil) : Number.POSITIVE_INFINITY;
    const aMs = Number.isFinite(aWake) ? aWake : Number.POSITIVE_INFINITY;
    const bMs = Number.isFinite(bWake) ? bWake : Number.POSITIVE_INFINITY;
    return aMs - bMs || a.id.localeCompare(b.id);
  });
  const visibleSnoozed = snoozedOpen
    ? snoozed
    : snoozed.filter((card) => threadKey(card.id, card.machine) === activeRootId);

  settled.sort((a, b) => {
    const aTs =
      sortOrder === "created_at"
        ? parseTimestampMs(a.createdAt ?? a.updatedAt)
        : parseTimestampMs(a.updatedAt);
    const bTs =
      sortOrder === "created_at"
        ? parseTimestampMs(b.createdAt ?? b.updatedAt)
        : parseTimestampMs(b.updatedAt);
    if (bTs !== aTs) return bTs - aTs;
    return b.updatedAt.localeCompare(a.updatedAt) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
  });
  const visibleSettled = foldOpen
    ? settled
    : settled.filter((card) => threadKey(card.id, card.machine) === activeRootId);

  return [...priority, ...sortedPins, ...visibleSettled, ...visibleSnoozed].map((card) => threadKey(card.id, card.machine));
}

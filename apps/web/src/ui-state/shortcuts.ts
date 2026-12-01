// Essential daily keyboard shortcuts for GOAT 2 (matching GOAT v1 DEFAULT_KEYBINDINGS in packages/shared/src/keybindings.ts).
// Pure resolver + DOM guard helpers so every shortcut and IME/input/modal guard is directly unit-tested.
import { isImeComposingEvent } from "./ime.ts";

export type DailyShortcutAction =
  | { readonly type: "open_command_palette" }
  | { readonly type: "toggle_sidebar" }
  | { readonly type: "new_thread" }
  | { readonly type: "jump_slot"; readonly index: number }
  | { readonly type: "toggle_diff" }
  | { readonly type: "toggle_right_panel" }
  | { readonly type: "close_active" }
  | { readonly type: "stop_turn" }
  | { readonly type: "toggle_model_picker" }
  | { readonly type: "previous_thread" }
  | { readonly type: "next_thread" }
  | { readonly type: "toggle_pin_thread" }
  | { readonly type: "toggle_settle_thread" }
  | { readonly type: "copy_thread_reference" }
  | { readonly type: "open_favorite_editor" }
  | { readonly type: "open_settings" };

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
}

export interface DailyShortcutContext {
  readonly platform: string;
  readonly inTerminal: boolean;
  readonly inEditable: boolean;
  readonly inNonComposerInput: boolean;
  readonly inContentEditable: boolean;
  readonly inSideChat: boolean;
  readonly inKeybindingCapture: boolean;
  readonly hasOverlay: boolean;
  readonly modelPickerOpen?: boolean | undefined;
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
}

export function isMacPlatform(platform: string): boolean {
  return /mac|iphone|ipad|ipod/i.test(platform);
}

/** Resolves a keyboard event into a daily GOAT 2 shortcut action, or null if guarded/unmatched. */
export function resolveDailyShortcut(
  event: ShortcutKeyEventLike,
  ctx: DailyShortcutContext,
  lookup?: DailyShortcutLookup,
): DailyShortcutAction | null {
  if (event.defaultPrevented || event.repeat) return null;
  // Never fire during IME composition (CJK / dead keys).
  if (isImeComposingEvent(event)) return null;
  if (ctx.inKeybindingCapture) return null;

  const key = event.key.toLowerCase();
  const mac = isMacPlatform(ctx.platform);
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

  const canToggleModelPicker =
    !ctx.inTerminal &&
    !ctx.hasOtherOverlay &&
    (!ctx.hasOverlay || ctx.modelPickerOpen === true);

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
          return { type: "open_command_palette" };
        case "sidebar.toggle": {
          const isBareModB = mod && !event.shiftKey && !event.altKey && (key === "b" || event.code === "KeyB");
          if (ctx.inContentEditable && isBareModB) return null;
          return { type: "toggle_sidebar" };
        }
        case "chat.new":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "new_thread" };
        case "diff.toggle":
          if (ctx.inTerminal) return null;
          return { type: "toggle_diff" };
        case "rightPanel.toggle":
          return { type: "toggle_right_panel" };
        case "rightPanel.close":
          if (ctx.hasOverlay || ctx.inTerminal) return null;
          return { type: "close_active" };
        case "modelPicker.toggle":
          if (!canToggleModelPicker) return null;
          return { type: "toggle_model_picker" };
        case "thread.previous":
          if (ctx.hasOverlay) return null;
          return { type: "previous_thread" };
        case "thread.next":
          if (ctx.hasOverlay) return null;
          return { type: "next_thread" };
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
          if (ctx.hasOverlay) return null;
          return { type: "open_favorite_editor" };
        default: {
          const jumpMatch = /^thread\.jump\.([1-9])$/.exec(command);
          if (jumpMatch) {
            if (ctx.hasOverlay) return null;
            return { type: "jump_slot", index: Number(jumpMatch[1]) - 1 };
          }
          return null;
        }
      }
    }
    // Preserve Cmd+\ convenience fallback for rightPanel.toggle while its binding is unchanged.
    if (
      mod &&
      !event.shiftKey &&
      !event.altKey &&
      (key === "\\" || event.code === "Backslash") &&
      (lookup.isDefaultCommandBinding?.("rightPanel.toggle") ?? false)
    ) {
      return { type: "toggle_right_panel" };
    }
    // Cmd+, (macOS) / Ctrl+, (Windows/Linux) -> open Settings (matches RailAccountMenu shortcut hint).
    if (mod && !event.shiftKey && !event.altKey && (key === "," || event.code === "Comma")) {
      if (ctx.hasOverlay || ctx.inTerminal) return null;
      return { type: "open_settings" };
    }
    return null;
  }

  if (!mod) return null;

  // Cmd+Alt+B -> toggle right panel (v1 rightPanel.toggle).
  if (event.altKey) {
    if (!event.shiftKey && (key === "b" || event.code === "KeyB")) return { type: "toggle_right_panel" };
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
    return null;
  }

  // Cmd+K (macOS) / Ctrl+K (Windows/Linux) -> open/toggle command palette globally, including from composer/inputs.
  if (key === "k" || event.code === "KeyK") {
    return { type: "open_command_palette" };
  }

  // Cmd+B -> toggle main sidebar (skip contenteditable rich text bold).
  if (key === "b" || event.code === "KeyB") {
    if (ctx.inContentEditable) return null;
    return { type: "toggle_sidebar" };
  }

  // Cmd+\ -> toggle right panel.
  if (key === "\\" || event.code === "Backslash") {
    return { type: "toggle_right_panel" };
  }

  // Cmd+O -> open active thread/project workspace in favorite editor (v1 editor.openFavorite).
  if (key === "o" || event.code === "KeyO") {
    if (ctx.hasOverlay) return null;
    return { type: "open_favorite_editor" };
  }

  // Cmd+1..9 -> jump to visible thread slot (in Threads mode) or rail slot (guarded when modal/overlay is open).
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

  // Cmd+D -> toggle diff/changes pane (v1 diff.toggle).
  if (key === "d" || event.code === "KeyD") {
    return { type: "toggle_diff" };
  }

  // Cmd+W -> close active closable tab/panel without closing the app window (guarded while modal/confirm dialog is open).
  if (key === "w" || event.code === "KeyW") {
    if (ctx.hasOverlay) return null;
    return { type: "close_active" };
  }

  // Cmd+, (macOS) / Ctrl+, (Windows/Linux) -> open Settings (guarded while overlay or terminal is focused).
  if (key === "," || event.code === "Comma") {
    if (ctx.hasOverlay) return null;
    return { type: "open_settings" };
  }

  return null;
}

const MODAL_OR_POPOVER_SELECTOR = [
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[role="listbox"]',
  '[data-slot="popover-popup"]',
  '[data-slot="menu-popup"]',
  '[data-slot="dialog-popup"]',
  '[data-slot="alert-dialog-popup"]',
  '[data-sidebar-overlay="true"]',
  '[data-right-panel-overlay="true"]',
  "[data-rail-search]",
  "[data-thread-details-panel]",
].join(",");

const NON_BLOCKING_OVERLAY_ANCESTOR_SELECTOR = [
  "[hidden]",
  '[data-slot="sheet-popup"]',
  '[data-slot="toast-popup"]',
  '[data-slot="toast-viewport"]',
  '[data-slot="toast-viewport-anchored"]',
].join(",");

function isNonBlockingOverlayElement(el: Element): boolean {
  if (typeof el.hasAttribute === "function" && el.hasAttribute("hidden")) return true;
  if (
    typeof el.matches === "function" &&
    el.matches('[data-slot="sheet-popup"], [data-slot="toast-popup"]')
  ) {
    return true;
  }
  if (
    typeof el.closest === "function" &&
    el.closest(NON_BLOCKING_OVERLAY_ANCESTOR_SELECTOR) !== null
  ) {
    return true;
  }
  return false;
}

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
  const inTerminal = Boolean(target?.closest?.(TERMINAL_SELECTOR));
  const inKeybindingCapture = Boolean(target?.closest?.("[data-keybinding-capture]"));
  const inExpandedCombobox = Boolean(target?.closest?.('[role="combobox"][aria-expanded="true"]'));
  let modelPickerOpen = false;
  let hasOtherOverlay = opts.confirmDialogActive;
  if (doc && typeof doc.querySelectorAll === "function") {
    const overlays = doc.querySelectorAll(MODAL_OR_POPOVER_SELECTOR);
    for (const el of overlays) {
      if (isNonBlockingOverlayElement(el)) continue;
      if (typeof el.hasAttribute === "function" && el.hasAttribute("data-model-panel")) {
        modelPickerOpen = true;
      } else {
        hasOtherOverlay = true;
      }
    }
  } else if (doc && typeof doc.querySelector === "function") {
    const found = doc.querySelector(MODAL_OR_POPOVER_SELECTOR);
    if (found && !isNonBlockingOverlayElement(found)) {
      if (typeof found.hasAttribute === "function" && found.hasAttribute("data-model-panel")) {
        modelPickerOpen = true;
      } else {
        hasOtherOverlay = true;
      }
    }
  }
  const hasOverlay = hasOtherOverlay || modelPickerOpen;
  const platform = opts.platform ?? (typeof navigator !== "undefined" ? navigator.platform : "");
  return {
    platform,
    inTerminal,
    inEditable,
    inNonComposerInput,
    inContentEditable,
    inSideChat,
    inKeybindingCapture,
    hasOverlay,
    modelPickerOpen,
    hasOtherOverlay,
    inExpandedCombobox,
    canStopTurn: opts.canStopTurn,
  };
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

const SIDEBAR_THREAD_ORDER_SYMBOL = Symbol.for("goat2.sidebarThreadOrder");

/** Reads visible sidebar thread IDs in display order for Cmd+1..9 thread jumping (v1 THREAD_JUMP_KEYBINDING_COMMANDS). */
export function visibleSidebarThreadIds(doc: Pick<Document, "querySelectorAll"> | null | undefined): string[] {
  if (!doc) return [];
  const listRoot = (doc as Partial<Document>).querySelector?.<HTMLElement>("[data-goat2-thread-list]");
  const virtualOrder = listRoot
    ? (listRoot as unknown as Record<symbol, unknown>)[SIDEBAR_THREAD_ORDER_SYMBOL]
    : undefined;
  if (Array.isArray(virtualOrder)) {
    return virtualOrder.filter((id): id is string => typeof id === "string" && id.length > 0);
  }
  const rows = doc.querySelectorAll<HTMLElement>("[data-goat2-thread-list] [data-sidebar-row]");
  const ids: string[] = [];
  for (const row of rows) {
    const raw = row.getAttribute("data-sidebar-row");
    if (!raw || raw.endsWith(":more") || raw.startsWith("shelf:")) continue;
    const sep = raw.indexOf("::");
    const threadId = sep >= 0 ? raw.slice(sep + 2) : raw;
    if (threadId) ids.push(threadId);
  }
  return ids;
}

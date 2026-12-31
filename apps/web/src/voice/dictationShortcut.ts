// The dictation shortcut as the composer matches it. Settings › Voice records it with the same key reading.
import { parseKeybindingShortcut, type KeybindingShortcutParts } from "@goat2/client/keybinding-shortcut";
import { isMacPlatform, matchesKeybindingShortcut, type ShortcutEventLike } from "@goat2/client/runtime/shared/keybindings";
import { getKeyboardLayoutMap } from "../keyboardLayout.ts";

/** Alt+Space opens the window menu on Windows and its keydown never reaches the page (electron/electron#49956). */
export function defaultDictationShortcut(platform: string): string {
  return isMacPlatform(platform) ? "alt+space" : "mod+shift+y";
}

export function dictationShortcut(chosen: string | null, platform: string): KeybindingShortcutParts | null {
  return parseKeybindingShortcut(chosen ?? defaultDictationShortcut(platform));
}

const HIDDEN_KEYS: ReadonlySet<string> = new Set(["Process", "Unidentified", "Dead"]);

/** An IME reports "Process" and macOS Option+Space a no-break space, so those keys are read from their position. */
export function dictationKeyEvent(event: KeyboardEvent): ShortcutEventLike & { readonly code: string } {
  const { code, metaKey, ctrlKey, altKey, shiftKey } = event;
  let key = code === "Space" ? " " : event.key;
  if (HIDDEN_KEYS.has(key)) {
    const printed = getKeyboardLayoutMap()?.get(code)?.toLowerCase() ?? "";
    key = /^[a-z]$/.test(printed) ? printed : code.replace(/^Key(?=[A-Z]$)/, "").toLowerCase();
  }
  return { key, code, metaKey, ctrlKey, altKey, shiftKey, getModifierState: (name) => event.getModifierState(name) };
}

/** AltGr writes text, although Windows reports it as Ctrl+Alt. */
export function typesWithAltGr(event: KeyboardEvent, platform: string): boolean {
  return !isMacPlatform(platform) && event.getModifierState("AltGraph");
}

export function matchesDictationShortcut(event: KeyboardEvent, chosen: string | null, platform: string): boolean {
  const shortcut = dictationShortcut(chosen, platform);
  if (shortcut === null || typesWithAltGr(event, platform)) return false;
  return matchesKeybindingShortcut(dictationKeyEvent(event), shortcut, platform, getKeyboardLayoutMap());
}

// GOAT 2: Cmd/Ctrl+R refreshes and Cmd/Ctrl+Shift+R hard-reloads a Browser tab's page, as in a web browser. The
// desktop handles the chords while the page itself has focus (apps/desktop/src/preview/Input.ts); these helpers handle
// them while focus is in the Browser panel's own chrome (Goat2BrowserHost) and while a person holds live control of a
// browser session (PreviewSessionPicture). Consuming the keydown there keeps it from the desktop's View > Reload and
// Force Reload accelerators, which reload the whole GOAT window and run only for a keydown the page left unhandled.
import type { ShortcutKeyEventLike } from "./shortcuts.ts";
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";

export type BrowserReloadChord = "refresh" | "hard-reload";

/**
 * Cmd+R / Cmd+Shift+R on macOS, Ctrl+R / Ctrl+Shift+R elsewhere. The R key is matched as the keybinding matcher does:
 * by its letter on a Latin layout, by the physical KeyR key when the layout types a non-Latin letter there.
 */
export function browserReloadChord(
  event: Pick<ShortcutKeyEventLike, "key" | "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey">,
  platform: string,
): BrowserReloadChord | null {
  if (event.altKey) return null;
  const mod = isMacPlatform(platform) ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (!mod) return null;
  const letter = event.key.toLowerCase();
  const isR = /^[a-z]$/u.test(letter) ? letter === "r" : event.code === "KeyR";
  if (!isR) return null;
  return event.shiftKey ? "hard-reload" : "refresh";
}

/**
 * Runs the reload chord for the Browser panel when focus is in it and no keybinding of the person's claims the chord.
 * A held chord stays consumed without reloading again. Returns true when it consumed the event.
 */
export function handleBrowserReloadShortcut<E extends ShortcutKeyEventLike & { preventDefault(): void }>(
  event: E,
  opts: {
    readonly browserFocused: boolean;
    readonly claimedByKeybinding?: ((event: E) => boolean) | undefined;
    readonly platform?: string | undefined;
    readonly dispatch: (action: BrowserReloadChord) => void;
  },
): boolean {
  if (event.defaultPrevented || !opts.browserFocused) return false;
  const platform = opts.platform ?? (typeof navigator === "undefined" ? "" : navigator.platform);
  const chord = browserReloadChord(event, platform);
  if (chord === null || opts.claimedByKeybinding?.(event)) return false;
  event.preventDefault();
  if (!event.repeat) opts.dispatch(chord);
  return true;
}

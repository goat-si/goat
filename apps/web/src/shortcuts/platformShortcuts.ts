// Canonical platform-accurate shortcut keycap formatter.
// Emits native macOS symbols (⌘ / ⌥ / ⇧ / ⌃) on darwin and crisp Ctrl / Alt / Shift / Super
// labels on Windows and Linux so stray macOS glyphs never leak onto non-macOS surfaces.
import { normalizePlatform, resolveHostOs, type DocumentPlatform, type HostOs } from "../lib/platform.ts";

const KEY_DISPLAY_NAMES: Readonly<Record<string, string>> = {
  esc: "Esc",
  escape: "Esc",
  space: "Space",
  enter: "Enter",
  return: "Enter",
  tab: "Tab",
  backspace: "Backspace",
  delete: "Delete",
  del: "Delete",
  arrowup: "Up",
  up: "Up",
  arrowdown: "Down",
  down: "Down",
  arrowleft: "Left",
  left: "Left",
  arrowright: "Right",
  right: "Right",
  pageup: "PageUp",
  pagedown: "PageDown",
  plus: "+",
  comma: ",",
  period: ".",
  slash: "/",
};

function resolveShortcutIsMac(platform?: HostOs | DocumentPlatform | string): boolean {
  if (platform === undefined) return resolveHostOs() === "darwin";
  if (platform.trim().toLowerCase() === "web") return resolveHostOs({ platform: "web" }) === "darwin";
  const normalized = normalizePlatform(platform);
  return normalized === "darwin";
}

/**
 * Splits an accelerator string (e.g. `"CommandOrControl+Shift+2"`, `"CommandOrControl++"`, `"+"`,
 * `"⌘⇧K"`, `"Mod+Alt+S"`) into individual key tokens without dropping standalone/trailing literal `+`
 * keys or emitting phantom extra `+` tokens on consecutive separators.
 */
function tokenizeAccelerator(raw: string): string[] {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return [];
  if (trimmed === "+") return ["+"];

  const tokens: string[] = [];
  let start = 0;
  let trailingPlus = false;
  for (let i = 0; i < trimmed.length; i += 1) {
    const ch = trimmed.charAt(i);
    if (ch === "+") {
      const part = trimmed.slice(start, i).trim();
      start = i + 1;
      if (part.length > 0) {
        tokens.push(part);
        trailingPlus = false;
      } else if (i === trimmed.length - 1) {
        trailingPlus = true;
      }
      continue;
    }
    if (ch === "⌘" || ch === "⌥" || ch === "⇧" || ch === "⌃") {
      const part = trimmed.slice(start, i).trim();
      start = i + 1;
      if (part.length > 0) {
        tokens.push(part);
      }
      tokens.push(ch);
      trailingPlus = false;
    }
  }
  const tail = trimmed.slice(start).trim();
  if (tail.length > 0) {
    tokens.push(tail);
  } else if (trailingPlus) {
    tokens.push("+");
  }
  return tokens;
}

function formatToken(token: string, isMac: boolean): string {
  if (token === "⌘") return isMac ? "⌘" : "Ctrl";
  if (token === "⌥") return isMac ? "⌥" : "Alt";
  if (token === "⇧") return isMac ? "⇧" : "Shift";
  if (token === "⌃") return isMac ? "⌃" : "Ctrl";

  const lower = token.toLowerCase();
  if (lower === "commandorcontrol" || lower === "cmdorctrl" || lower === "mod") {
    return isMac ? "⌘" : "Ctrl";
  }
  if (lower === "command" || lower === "cmd" || lower === "meta" || lower === "super") {
    return isMac ? "⌘" : "Super";
  }
  if (lower === "control" || lower === "ctrl") {
    return isMac ? "⌃" : "Ctrl";
  }
  if (lower === "shift") {
    return isMac ? "⇧" : "Shift";
  }
  if (lower === "alt" || lower === "option" || lower === "opt" || lower === "altgr") {
    return isMac ? "⌥" : "Alt";
  }
  const named = KEY_DISPLAY_NAMES[lower];
  if (named !== undefined) return named;
  return token.length === 1 ? token.toUpperCase() : token;
}

/**
 * Formats an accelerator into individual keycap tokens for the target platform.
 * macOS receives `⌘` / `⌥` / `⇧` / `⌃`; Windows and Linux receive `Ctrl` / `Alt` / `Shift` / `Super`.
 */
export function formatPlatformShortcutParts(
  accelerator: string,
  platform?: HostOs | DocumentPlatform | string,
): readonly string[] {
  const tokens = tokenizeAccelerator(accelerator);
  if (tokens.length === 0) return [];
  const isMac = resolveShortcutIsMac(platform);
  return tokens.map((token) => formatToken(token, isMac));
}

/**
 * Formats an accelerator into a display string for the target platform:
 * compact symbols on macOS (`"⌘⇧2"`, `"⌘⌥S"`) and `+`-joined labels on Windows/Linux (`"Ctrl+Shift+2"`, `"Ctrl+Alt+S"`).
 */
export function formatPlatformShortcutLabel(
  accelerator: string,
  platform?: HostOs | DocumentPlatform | string,
): string {
  const parts = formatPlatformShortcutParts(accelerator, platform);
  if (parts.length === 0) return "";
  return resolveShortcutIsMac(platform) ? parts.join("") : parts.join("+");
}

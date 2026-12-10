// Multiplexer shortcuts (Part 7 P1-26, MUX-2). Matched on KeyboardEvent.code so Shift and Option never change the key:
// Cmd+Option+T quick terminal, Cmd+Shift+Enter zoom, Cmd+W detach pane, Cmd+Option+W dissolve this Space,
// Cmd+Option+Shift+W dissolve all Spaces, Cmd+Shift+= equalize; MUX-3: Cmd+D / Cmd+Shift+D split a terminal pane
// (right / down) in its live folder, Cmd+Shift+L sends a terminal selection to the chat. Cmd is Ctrl off macOS. Pure.
export type MuxShortcut = "quickTerminal" | "zoom" | "closePane" | "dissolveSpace" | "dissolveAllSpaces" | "equalize" | "splitTerminal" | "splitTerminalDown" | "sendToChat";

export interface MuxKeyEventLike {
  readonly code: string;
  readonly key?: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly repeat?: boolean;
  readonly isComposing?: boolean;
}

export function isMacPlatform(platform: string): boolean {
  return /mac|iphone|ipad|ipod/i.test(platform);
}

export function matchMuxShortcut(event: MuxKeyEventLike, platform: string): MuxShortcut | null {
  if (event.repeat || event.isComposing) return null;
  const mac = isMacPlatform(platform);
  const mod = mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (!mod) return null;
  const { altKey: alt, shiftKey: shift, code } = event;
  if (code === "KeyT" && alt && !shift) return "quickTerminal";
  if ((code === "Enter" || code === "NumpadEnter") && shift && !alt) return "zoom";
  if (code === "KeyW" && alt && shift) return "dissolveAllSpaces";
  if (code === "KeyW" && alt) return "dissolveSpace";
  if (code === "KeyW" && !shift) return "closePane";
  if (code === "Equal" && shift && !alt) return "equalize";
  if (code === "KeyD" && !alt) return shift ? "splitTerminalDown" : "splitTerminal";
  if (code === "KeyL" && shift && !alt) return "sendToChat";
  return null;
}

export function muxShortcutLabel(shortcut: MuxShortcut, platform: string): string {
  const mac = isMacPlatform(platform);
  const mod = mac ? "\u2318" : "Ctrl+";
  const alt = mac ? "\u2325" : "Alt+";
  const shift = mac ? "\u21e7" : "Shift+";
  switch (shortcut) {
    case "quickTerminal": return mod + alt + "T";
    case "zoom": return mod + shift + (mac ? "\u21a9" : "Enter");
    case "closePane": return mod + "W";
    case "dissolveSpace": return mod + alt + "W";
    case "dissolveAllSpaces": return mod + alt + shift + "W";
    case "equalize": return mod + shift + "=";
    case "splitTerminal": return mod + "D";
    case "splitTerminalDown": return mod + shift + "D";
    case "sendToChat": return mod + shift + "L";
  }
}


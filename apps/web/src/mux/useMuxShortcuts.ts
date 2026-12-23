// Multiplexer shortcuts (Part 7 P1-26, MUX-2), in the window's capture phase so a pane's own keys never see a handled
// chord. Cmd+W inside a Space pane detaches the pane (terminal panes too: v1's terminal.close would end the PTY);
// Cmd+Shift+Enter in a composer stays v1's steer-queued-message, so zoom yields there.
import { useEffect } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { matchMuxShortcut, type MuxShortcut } from "./muxShortcuts.ts";

export type MuxShortcutHandlers = Partial<Record<MuxShortcut, (event: KeyboardEvent) => boolean>>;

/** Whether the chord applies where the focus is (pure; see the file comment). */
export function muxShortcutApplies(shortcut: MuxShortcut, target: Element | null): boolean {
  if (shortcut === "zoom") return target?.closest("[data-chat-composer-area]") == null;
  if (shortcut === "closePane") return target?.closest("[data-mux-pane-id]") != null;
  if (shortcut === "splitTerminal" || shortcut === "splitTerminalDown") return target?.closest("[data-mux-pane-kind]")?.getAttribute("data-mux-pane-kind") === "terminal" && target.closest("[data-mux-pane-id]") != null;
  if (shortcut === "sendToChat") return target?.closest("[data-terminal-owner]") != null;
  if (/^(?:focus|swap)\./.test(shortcut)) return target?.closest('[role="dialog"], [role="alertdialog"]') == null;
  return true;
}

export function useMuxShortcuts(handlers: MuxShortcutHandlers, platform: string): void {
  const latest = useLatestRef(handlers);
  // ratchet-allow react-effect-hooks -- one window keydown listener (capture) for the multiplexer chords
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const shortcut = matchMuxShortcut(event, platform);
      if (shortcut === null) return;
      const target = event.target instanceof Element ? event.target : null;
      if (!muxShortcutApplies(shortcut, target)) return;
      const handled = latest.current[shortcut]?.(event) ?? false;
      if (!handled) return;
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [platform]);
}


// P14-6: a terminal hidden in this window gives its client-side scrollback back after a minute, as the host suspends
// the buffer of a terminal nobody watches after TERMINAL_HISTORY_IDLE_SUSPEND_SECS (60 s) without output
// (crates/goat2-contracts/src/limits.rs, goat2-host-terminal service/suspend.rs). The viewport disposes its Ghostty
// surface (the WASM terminal with up to 10 MB of scrollback, its canvas and render rows) but keeps the host watch and
// its bounded replay buffer; showing it again builds a new surface from that buffer, as a terminal moved between the
// drawer and the right panel does, so nothing is sent again and live output is never split. The check runs only in
// the page's idle reclaim passes (lib/idleMemoryReclaim.ts): no timer per terminal.

/** How long a terminal stays hidden, with no output or input in its thread, before its scrollback is suspended. */
export const WEB_TERMINAL_IDLE_SUSPEND_MS = 60_000;

/**
 * True once the viewport has been hidden, and its thread's terminals quiet, for WEB_TERMINAL_IDLE_SUSPEND_MS.
 * `hiddenSince` is null while the viewport is shown; `lastActivityAt` is null when the thread had none recently.
 */
export function terminalScrollbackSuspendDue(now: number, hiddenSince: number | null, lastActivityAt: number | null): boolean {
  if (hiddenSince === null) return false;
  const idleSince = lastActivityAt === null ? hiddenSince : Math.max(hiddenSince, lastActivityAt);
  return now - idleSince >= WEB_TERMINAL_IDLE_SUSPEND_MS;
}

// When an automatic desktop update may quit the app, and how the relaunched app shows itself
// (docs/design/macos-first-run-update.md S2, findings 2 and 3).

/** How long the person has not touched this computer (seconds), e.g. Electron's powerMonitor.getSystemIdleTime(). */
export interface PresencePort {
  awaySeconds(): number;
}

/** An automatic update restarts the app only after the person has been away this long. */
export const AUTO_RESTART_AWAY_SECONDS = 300;

/** True when nothing tells presence (tests, platforms without a port) or the person has been away long enough. */
export function isPersonAway(presence: PresencePort | undefined): boolean {
  if (presence === undefined) return true;
  try {
    const seconds = presence.awaySeconds();
    return Number.isFinite(seconds) && seconds >= AUTO_RESTART_AWAY_SECONDS;
  } catch {
    return false;
  }
}

/** The swap helper passes this to an app it relaunches after an automatic update (open -n -g ... --args). */
export const BACKGROUND_RELAUNCH_FLAG = "--goat2-background-relaunch";

/** One-shot: true for the first caller when the app was relaunched in the background, false afterwards. */
export function backgroundRelaunch(argv: readonly string[]): { take(): boolean } {
  let pending = argv.includes(BACKGROUND_RELAUNCH_FLAG);
  return {
    take(): boolean {
      const value = pending;
      pending = false;
      return value;
    },
  };
}

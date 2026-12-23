// Whether this browser left the welcome flow part way (WelcomePopup writes it). FirstRunIdentityGate reads it on every
// start; it lives apart from WelcomePopup so the gate does not pull the welcome flow into the entry chunk.
export const WELCOME_IN_PROGRESS_KEY = "goat2.welcome.inProgress";

export function readWelcomeInProgress(): boolean {
  try {
    return globalThis.localStorage?.getItem(WELCOME_IN_PROGRESS_KEY) === "1";
  } catch {
    return false;
  }
}

// Whether a person closed the welcome themselves (×, Esc or Skip): a reload then leaves them alone. Replaying it from
// Settings › General ignores and clears this.
export const WELCOME_DISMISSED_KEY = "goat2.welcome.dismissed";

export function readWelcomeDismissed(): boolean {
  try {
    return globalThis.localStorage?.getItem(WELCOME_DISMISSED_KEY) === "1";
  } catch {
    return false;
  }
}

export function writeWelcomeDismissed(dismissed: boolean): void {
  try {
    if (dismissed) globalThis.localStorage?.setItem(WELCOME_DISMISSED_KEY, "1");
    else globalThis.localStorage?.removeItem(WELCOME_DISMISSED_KEY);
  } catch {
    // Private mode: the dismissal lasts for this window only.
  }
}

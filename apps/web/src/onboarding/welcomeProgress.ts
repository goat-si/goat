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

// How long a page's first account read holds the app back, per host (its address and token). It holds everyone until the
// read is final, that is until no retry is due. Only a person who chose to go on without signing in stops waiting
// earlier: at the first answer, also "Pen is not running", or after LOCAL_WAIT_MS. The read then goes on behind them.

/** An answer usually comes within this time, and then a signed-in owner's own data opens at once instead of replacing an empty workspace. */
const LOCAL_WAIT_MS = 500;

let finalFor: string | null = null;
let answeredFor: string | null = null;
let enteredFor: string | null = null;
let localWait: ReturnType<typeof setTimeout> | null = null;

function stopLocalWait(): void {
  if (localWait !== null) clearTimeout(localWait);
  localWait = null;
}

export function initialReadStarted(host: string, onChange: () => void): void {
  stopLocalWait();
  if (finalFor === host || answeredFor === host) return;
  localWait = setTimeout(() => { if (initialReadAnswered(host, false)) onChange(); }, LOCAL_WAIT_MS);
}

/** Records an answer, or that a retry is due after it (final false). True when that is news. */
export function initialReadAnswered(host: string, final: boolean): boolean {
  stopLocalWait();
  if ((final ? finalFor : answeredFor) === host) return false;
  if (final) finalFor = host;
  else answeredFor = host;
  return true;
}

/** Someone who chose local use and is in already starts a sign-in, which takes the choice back: they stay in. */
export function initialReadEntered(host: string): void {
  if (answeredFor === host) enteredFor = host;
}

/** Whether the app still waits; null: no host yet. A choice for local use withdrawn otherwise brings the whole wait back. */
export function initialReadPending(host: string | null, chosenLocal: boolean): boolean {
  if (host === null) return finalFor === null;
  return finalFor !== host && enteredFor !== host && !(chosenLocal && answeredFor === host);
}

export function resetInitialRead(): void {
  stopLocalWait();
  finalFor = null;
  answeredFor = null;
  enteredFor = null;
}

// Where provider UI outside Providers sends the person (picker "Sign in", "+"): App installs the opener. A window without
// Settings (a pop-out thread) installs none, and its picker says where to go instead of offering a button.
export interface ProvidersTarget {
  readonly view?: "add";
  readonly instanceId?: string;
  /** The machine Settings > Providers opens on: a node id, null for this machine, absent to keep the one it shows. */
  readonly scopeMachine?: string | null;
}

let opener: ((target: ProvidersTarget) => void) | null = null;
export function setProvidersOpener(f: typeof opener) { opener = f; }
/** False in a window that has no Settings to open. */
export const canOpenProviders = () => opener !== null;

/** How long the opened page may take to show the provider (another machine's list arrives later) and still get focus. */
const FOCUS_REQUEST_MS = 30_000;
let focusRequest: { readonly instanceId: string; readonly machineId: string | null | undefined; readonly at: number } | null = null;

export function openProviders(target: ProvidersTarget = {}) {
  if (!opener) return;
  focusRequest = target.instanceId ? { instanceId: target.instanceId, machineId: target.scopeMachine, at: Date.now() } : null;
  opener(target);
}

/** Whether the provider page now showing is the one openProviders asked for. Asking uses the request up, so a later visit
 * never moves focus. It lives here and not in settingsSearch, which is saved and replayed by back and forward. */
export function takeProviderFocus(instanceId: string, machineId: string | null): boolean {
  const wanted = focusRequest;
  focusRequest = null;
  return wanted !== null && wanted.instanceId === instanceId && Date.now() - wanted.at < FOCUS_REQUEST_MS &&
    (wanted.machineId === undefined || wanted.machineId === machineId);
}

/** The settingsSearch that shows `target` when Settings showed `current` before. */
export function providersSearch(current: Readonly<Record<string, string>> | undefined, target: ProvidersTarget): Record<string, string> {
  const machine = target.scopeMachine === undefined ? current?.scopeMachine : target.scopeMachine;
  return {
    ...(machine ? { scopeMachine: machine } : {}),
    ...(target.view ? { view: target.view } : target.instanceId ? { instanceId: target.instanceId } : {}),
  };
}

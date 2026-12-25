// The UI state store for one session owner (main.tsx): a ?fake= scene keeps nothing, the demo has its own key, and a
// verified owner keeps its rail, pins and layout under a key that outlives host restarts and app updates
// (host/hostIdentity.ts hostUiScope) and changes with a sign-out or another account.
import type { HostClient } from "../host/client.ts";
import { hostUiScopes, localUseScope } from "../host/hostIdentity.ts";
import { UiStore, type UiState } from "./uiState.ts";

const UI_KEY_PREFIX = "goat2.ui.v3.";
/** #6023's key: one per host server start (its scope hashed the host credential), so each restart orphaned the last. */
const PER_RUN_KEY_PREFIX = "goat2.ui.v2.";
/** The key before #6023: one for every owner of this origin. */
const SHARED_KEY = "goat2.ui.v1";
/**
 * What the shared key hands over. It names no owner, so only layout that says nothing about an account goes: the rail's
 * built-in destinations and which panes are open. Pins, rail bots, provider choices, navigation and read state stay.
 */
const SHARED_SETTINGS = [
  "railPrefs", "sidebarOpen", "panelOpen", "threadsFoldOpen", "snoozedShelfOpen",
] as const satisfies ReadonlyArray<keyof UiState>;

export function sessionUiStore(client: HostClient, initial: Partial<UiState>, scene: string | null): UiStore {
  if (scene) return new UiStore(initial, null);
  if (client.getSnapshot().demo) return new UiStore(initial, "goat2.demo.ui.v1");
  const scope = hostUiScopes.get(client);
  if (!scope) return new UiStore(initial, null);
  const key = UI_KEY_PREFIX + scope;
  // The earlier keys are an account's: signed-out use takes nothing from them.
  if (scope !== localUseScope()) adoptEarlierUi(key, client.storageScope ?? null);
  return new UiStore(initial, key);
}

/**
 * A verified owner without a v3 key takes the state it kept under its current per-run key (same owner, same host run),
 * else the layout from the shared pre-#6023 key. The adopted per-run key is removed (other hosts' per-run keys are left
 * to their own owners), and the shared key goes after its one hand-over so a later account never takes it.
 */
function adoptEarlierUi(key: string, runScope: string | null): void {
  try {
    const perRunKey = runScope ? PER_RUN_KEY_PREFIX + runScope : null;
    if (localStorage.getItem(key) === null) {
      const perRun = perRunKey ? localStorage.getItem(perRunKey) : null;
      const adopted = perRun ?? sharedSettings(localStorage.getItem(SHARED_KEY));
      if (adopted !== null) localStorage.setItem(key, adopted);
    }
    if (perRunKey) localStorage.removeItem(perRunKey);
    localStorage.removeItem(SHARED_KEY);
  } catch { /* storage refused: the store starts from its defaults, as before */ }
}

function sharedSettings(raw: string | null): string | null {
  if (raw === null) return null;
  try {
    const saved: unknown = JSON.parse(raw);
    if (typeof saved !== "object" || saved === null || Array.isArray(saved)) return null;
    const picked: Record<string, unknown> = {};
    for (const field of SHARED_SETTINGS) if (field in saved) picked[field] = (saved as Record<string, unknown>)[field];
    return Object.keys(picked).length > 0 ? JSON.stringify(picked) : null;
  } catch { return null; }
}

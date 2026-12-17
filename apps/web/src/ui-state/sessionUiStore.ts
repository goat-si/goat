// The UI state store for one session owner (main.tsx): a ?fake= scene keeps nothing, the demo has its own key, and a
// verified owner keeps its rail, pins and layout under a key that outlives host restarts and app updates
// (host/hostIdentity.ts hostUiScope) and changes with a sign-out or another account.
import type { HostClient } from "../host/client.ts";
import { hostUiScopes } from "../host/hostIdentity.ts";
import { UiStore, type UiState } from "./uiState.ts";

const UI_KEY_PREFIX = "goat2.ui.v3.";
/** #6023's key: one per host server start (its scope hashed the host credential), so each restart orphaned the last. */
const PER_RUN_KEY_PREFIX = "goat2.ui.v2.";
/** The key before #6023: one for every owner of this origin. */
const SHARED_KEY = "goat2.ui.v1";
/** What the shared key hands over: the person's settings, never navigation or read state. */
const SHARED_SETTINGS = [
  "pinned", "railBots", "railPrefs", "sidebarOpen", "panelOpen", "threadsFoldOpen", "snoozedShelfOpen",
  "providersKeptOff", "providersHidden", "hiddenBotSuggestions",
] as const satisfies ReadonlyArray<keyof UiState>;

export function sessionUiStore(client: HostClient, initial: Partial<UiState>, scene: string | null): UiStore {
  if (scene) return new UiStore(initial, null);
  if (client.getSnapshot().demo) return new UiStore(initial, "goat2.demo.ui.v1");
  const scope = hostUiScopes.get(client);
  if (!scope) return new UiStore(initial, null);
  const key = UI_KEY_PREFIX + scope;
  adoptEarlierUi(key, client.storageScope ?? null);
  return new UiStore(initial, key);
}

/**
 * A verified owner without a v3 key takes the state it kept under its current per-run key (same owner, same host run),
 * else the settings from the shared pre-#6023 key. Then both earlier formats are removed: no client reads per-run keys
 * any more (each named a host run that is gone), and the shared key goes after its one hand-over so a later account
 * never inherits it.
 */
function adoptEarlierUi(key: string, runScope: string | null): void {
  try {
    if (localStorage.getItem(key) === null) {
      const perRun = runScope ? localStorage.getItem(PER_RUN_KEY_PREFIX + runScope) : null;
      const adopted = perRun ?? sharedSettings(localStorage.getItem(SHARED_KEY));
      if (adopted !== null) localStorage.setItem(key, adopted);
    }
    for (let i = localStorage.length - 1; i >= 0; i -= 1) {
      const name = localStorage.key(i);
      if (name !== null && (name === SHARED_KEY || name.startsWith(PER_RUN_KEY_PREFIX))) localStorage.removeItem(name);
    }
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

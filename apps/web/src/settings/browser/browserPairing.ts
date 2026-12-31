// The settings of the browser extension's own encrypted connection: on or off, its pairing code and the paired browsers.
import { useSyncExternalStore } from "react";
import { buildAuthHeaders, buildBridgeUrl, chromeBridgeScopeKey, resolveBridgeEndpoint } from "../chromeBridgeStore.ts";
import { createScopedStore, type ScopedStoreEntry } from "../../lib/scopedStore.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";

export interface PairedBrowserItem {
  readonly id: string;
  /** The same as in the bridge status, while this browser is connected. */
  readonly profileKey: string;
  readonly pairedAtMs: number;
}

export interface BrowserPairingStatus {
  readonly enabled: boolean;
  readonly port: number;
  /** Why the port is not open while the connection is on. */
  readonly error: string | null;
  readonly browsers: readonly PairedBrowserItem[];
  /** The last code can still be used. */
  readonly codeWaits: boolean;
  readonly remote: { readonly enabled: boolean; readonly error: string | null };
  /** Only in the answer to `pair`. */
  readonly pairing?: { readonly code: string };
}

export type BrowserPairingAction =
  | { readonly action: "enable" | "disable" | "enableRemote" | "disableRemote" | "pair" }
  | { readonly action: "remove"; readonly id: string };

export interface BrowserPairingFailure {
  /** The host's error code, or null when it did not answer. */
  readonly code: string | null;
  readonly message: string | null;
}

interface ShownCode {
  readonly text: string;
  /** The pairings there were before it. */
  readonly before: ReadonlySet<string>;
  /** Readings since the host spent it. The browser is listed only once the pairing is stored. */
  readonly spent: number;
}

interface PairingState {
  readonly status: BrowserPairingStatus | null;
  readonly failure: BrowserPairingFailure | null;
  /** The host did not answer, so its next answer ends the failure. */
  readonly unread: boolean;
  readonly busy: boolean;
  readonly code: ShownCode | null;
}

const REFRESH_WITH_CODE_MS = 1_500;
/** Without a code to watch, every third time. */
const SLOW = 3;
/** So many readings later, a browser that is not listed was not paired. */
const PAIRING_READS = 3;

const { emit, getOrCreateEntry, getStableSnapshot, getStableSubscribe, noopSnapshot, noopSubscribe } = createScopedStore<PairingState>({
  initialSnapshot: { status: null, failure: null, unread: false, busy: false, code: null },
});

const pairingOf = (browser: PairedBrowserItem) => `${browser.id}@${browser.pairedAtMs}`;

async function ask(machineId: string | null, action?: BrowserPairingAction): Promise<BrowserPairingStatus | BrowserPairingFailure> {
  const endpoint = resolveBridgeEndpoint();
  if (!endpoint) return { code: null, message: null };
  try {
    const response = await endpoint.fetchFn(buildBridgeUrl(endpoint.base, "/api/browser/chrome-bridge/ws", machineId), {
      method: action ? "POST" : "GET",
      headers: buildAuthHeaders(endpoint.token, action !== undefined),
      cache: "no-store",
      ...(action ? { body: JSON.stringify(action) } : {}),
    });
    const answer = (await response.json()) as BrowserPairingStatus & { readonly error?: { code?: string; message?: string } };
    if (response.ok) return answer;
    return { code: answer.error?.code ?? null, message: answer.error?.message ?? null };
  } catch {
    return { code: null, message: null };
  }
}

const codeWaits = ({ code }: PairingState) => code !== null && code.spent < PAIRING_READS;

async function read(entry: ScopedStoreEntry<PairingState>, machineId: string | null): Promise<void> {
  const asked = entry.generation;
  const answer = await ask(machineId);
  // The person did something meanwhile, so this is out of date.
  if (asked !== entry.generation) return;
  const now = entry.snapshot;
  if (!("enabled" in answer)) return emit(entry, { ...now, failure: answer, unread: true });
  const code = now.code === null || answer.codeWaits ? now.code : { ...now.code, spent: now.code.spent + 1 };
  emit(entry, { ...now, status: answer, code, failure: now.unread ? null : now.failure, unread: false });
}

function watch(entry: ScopedStoreEntry<PairingState>, machineId: string | null): () => void {
  void read(entry, machineId);
  let tick = 0;
  return visibleInterval(() => {
    if (codeWaits(entry.snapshot) || ++tick % SLOW === 0) void read(entry, machineId);
  }, REFRESH_WITH_CODE_MS);
}

async function change(key: string, machineId: string | null, action: BrowserPairingAction): Promise<void> {
  const entry = getOrCreateEntry(key);
  if (entry.snapshot.busy) return;
  entry.generation += 1;
  emit(entry, { ...entry.snapshot, busy: true, failure: null, unread: false });
  const answer = await ask(machineId, action);
  entry.generation += 1;
  if (!("enabled" in answer)) return emit(entry, { ...entry.snapshot, busy: false, failure: answer, unread: answer.code === null });
  const { pairing, ...status } = answer;
  // Without the browser it just paired, a spent code would look like one that failed.
  const over = !status.enabled || (action.action === "remove" && !status.codeWaits);
  const kept = over ? null : entry.snapshot.code;
  const code = pairing ? { text: pairing.code, before: new Set(status.browsers.map(pairingOf)), spent: 0 } : kept;
  emit(entry, { ...entry.snapshot, status, busy: false, code });
}

/** The code while it works, then how it ended. */
function codeState(state: PairingState): "waits" | "ended" | "paired" | null {
  const { code, status } = state;
  if (code === null || status === null) return null;
  if (status.browsers.some((browser) => !code.before.has(pairingOf(browser)))) return "paired";
  return codeWaits(state) ? "waits" : "ended";
}

export function useBrowserPairing(machineId: string | null, scopeGeneration: number, available: boolean) {
  const key = chromeBridgeScopeKey(machineId, scopeGeneration);
  const subscribe = available
    ? getStableSubscribe(key, undefined, (entry) => watch(entry, machineId))
    : noopSubscribe;
  const state = useSyncExternalStore(subscribe, available ? getStableSnapshot(key) : noopSnapshot, noopSnapshot);
  return {
    status: state.status,
    failure: state.failure,
    busy: state.busy,
    code: state.code?.text ?? null,
    codeState: codeState(state),
    change: (action: BrowserPairingAction) => change(key, machineId, action),
  };
}

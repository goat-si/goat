import { readHostRecord } from "../hostAttach.ts";
import type { HostState } from "../hostSupervisor.ts";
import { hostReady } from "./hostWindowTitle.ts";

export interface MainScreenRelayTarget {
  readonly wsUrl: string;
  readonly token: string;
  readonly credential: string;
}

/**
 * The ready host address and token, plus the relay credential of the same server start.
 * host.json token, pid and generation must match what the supervisor knows; a reused
 * GOAT2_HOST_TOKEN alone does not. Otherwise null.
 */
export function createScreenRelayTargetLookup(dataDir: string): (state: HostState) => MainScreenRelayTarget | null {
  let relayCredential: { readonly start: string; readonly credential: string | null } | null = null;
  return function screenRelayTarget(state: HostState): MainScreenRelayTarget | null {
    const wsUrl = state.announce?.wsUrl;
    if (!hostReady(state) || !wsUrl || !state.token) return null;
    const start = JSON.stringify([state.pid, state.announce?.generation ?? null, state.token]);
    if (relayCredential?.start !== start) {
      const record = readHostRecord(dataDir);
      const same =
        record !== null &&
        record.token === state.token &&
        record.pid === state.pid &&
        (state.announce?.generation == null || String(record.generation) === String(state.announce.generation));
      relayCredential = { start, credential: same ? record.screenRelayCredential : null };
    }
    return relayCredential.credential ? { wsUrl, token: state.token, credential: relayCredential.credential } : null;
  };
}

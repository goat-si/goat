// The event socket of a Live v2 session, and how a page takes a session up again after its socket was lost to sleep, a
// network change or a restarted connection. The host keeps a WebRTC session for two minutes (DetachPolicy in
// crates/goat2-host-speech realtime/v2/wire.rs), because its audio never ran through the socket.
import { openLiveVoiceSocket } from "./liveVoiceCapabilities.ts";

/** What this page understands beyond the first version. Older hosts ignore it. */
const SOCKET_CAPS = "&caps=approval,reattach";
/** A little less than the host waits, so the last attempt can still find the session. */
const REATTACH_WINDOW_MS = 115_000;
const FIRST_RETRY_MS = 500;
const MAX_RETRY_MS = 5_000;
/** A page cannot read why a socket was refused. Twice in a row, right after a ticket, means the session is gone. */
const MAX_REFUSALS = 2;

export function openLiveV2Socket(base: string, sessionId: string, authQuery: string): Promise<WebSocket> {
  return openLiveVoiceSocket(base, "/ws/speech/live/v2/" + encodeURIComponent(sessionId), authQuery + SOCKET_CAPS);
}

export interface LiveV2ReattachDeps {
  readonly base: string;
  readonly sessionId: string;
  /** Asks the host for a socket ticket: the answer also tells that the host can be reached. */
  readonly wsAuthQuery: () => Promise<string | null>;
  /** False once the person ended or replaced the call. */
  readonly wanted: () => boolean;
}

/** A new socket for the same session, or null when the session is gone, unreachable for too long or no longer wanted. */
export async function reattachLiveV2Socket(deps: LiveV2ReattachDeps): Promise<WebSocket | null> {
  const deadline = Date.now() + REATTACH_WINDOW_MS;
  let refusals = 0;
  for (let wait = FIRST_RETRY_MS; deps.wanted() && Date.now() < deadline; wait = Math.min(wait * 2, MAX_RETRY_MS)) {
    const authQuery = await deps.wsAuthQuery().catch(() => null);
    if (authQuery && deps.wanted()) {
      try {
        return await openLiveV2Socket(deps.base, deps.sessionId, authQuery);
      } catch {
        refusals += 1;
        if (refusals >= MAX_REFUSALS) return null;
      }
    } else refusals = 0;
    if (!deps.wanted()) break;
    await new Promise((resolve) => setTimeout(resolve, wait));
  }
  return null;
}

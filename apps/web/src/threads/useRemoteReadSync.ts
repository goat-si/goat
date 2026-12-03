// Remote read marks (remoteReadSync.ts) are sent from the app shell, not the thread screen: reads queued by Mark all as
// read keep going, and failed ones are retried, whichever mode the person switches to.
import { useEffect, useRef } from "react";
import { remoteReadToast } from "@v1/surfaces";
import { useClient } from "../host/HostProvider.tsx";
import type { ThreadCard } from "../host/wire.ts";
import type { ReadPosition } from "./readState.ts";
import { REMOTE_READ_RETRY_MS, RemoteReadSync, pendingRemoteReads, sendRemoteRead } from "./remoteReadSync.ts";

const remoteReads = new RemoteReadSync();

/**
 * Remote reads made here that their machine has not confirmed (just made, it was offline, this device was offline, or
 * the read was made before remote read marks existed): sent when cards or read positions change, and every
 * REMOTE_READ_RETRY_MS so a failed one is tried again even when that machine's link resumes without new cards.
 */
export function useRemoteReadSync(
  cards: Readonly<Record<string, ThreadCard>>,
  positions: Readonly<Record<string, ReadPosition>> | undefined,
): void {
  const client = useClient();
  const inputs = useRef({ cards, positions: positions ?? {} });
  inputs.current = { cards, positions: positions ?? {} };
  // The current pass: a send that finishes runs it (not the pass of an effect run that has ended), nothing once unmounted.
  const current = useRef<() => void>(() => {});
  // ratchet-allow react-effect-hooks -- Syncs read marks to an external system (the machine that owns the thread) when its cards arrive.
  useEffect(() => {
    const pass = () => {
      const { cards: now, positions: read } = inputs.current;
      for (const pending of pendingRemoteReads(now, read, remoteReads, Date.now()))
        // Each finished send makes room for the next pending one (at most MAX_REMOTE_READS_IN_FLIGHT at once).
        void sendRemoteRead(client, remoteReads, pending.key, pending.card, pending.seq, remoteReadToast).then(() => current.current());
    };
    current.current = pass;
    pass();
    const timer = setInterval(pass, REMOTE_READ_RETRY_MS);
    return () => {
      clearInterval(timer);
      if (current.current === pass) current.current = () => {};
    };
  }, [cards, positions, client]);
}

// Remote read marks (remoteReadSync.ts) are sent from the app shell, not the thread screen: reads queued by Mark all as
// read keep going, and failed ones are retried, whichever mode the person switches to.
import { useEffect, useRef } from "react";
import { remoteReadToast } from "../surfaces.shell.ts";
import { useClient } from "../host/HostProvider.tsx";
import type { ThreadCard } from "../host/wire.ts";
import type { ReadPosition } from "./readState.ts";
import { HOST_WITHOUT_REMOTE_READS_NOTICE, REMOTE_READ_RETRY_MS, RemoteReadSync, createPendingRemoteReads, remoteReadCommands, sendRemoteReads } from "./remoteReadSync.ts";

const remoteReads = new RemoteReadSync();
let toldHostWithoutRemoteReads = false;

/**
 * Remote reads made here that their machine has not confirmed (just made, it was offline, this device was offline, or
 * the read was made before remote read marks existed): sent when cards or read positions change, and every
 * REMOTE_READ_RETRY_MS so a failed one is tried again even when that machine's link resumes without new cards.
 */
export function useRemoteReadSync(
  positions: Readonly<Record<string, ReadPosition>> | undefined,
): void {
  const client = useClient();
  // The current pass: a send that finishes runs it (not the pass of an effect run that has ended), nothing once unmounted.
  const current = useRef<() => void>(() => {});
  // ratchet-allow react-effect-hooks -- Syncs read marks to an external system (the machine that owns the thread) when its cards arrive.
  useEffect(() => {
    if (!positions || Object.keys(positions).length === 0) return;
    const pendingReads = createPendingRemoteReads(positions);
    let lastCards: Readonly<Record<string, ThreadCard>> | undefined;
    let lastSupport: boolean | null | undefined;
    const pass = () => {
      const cards = client.getSnapshot().state.cards;
      const batch = client.markReadMany();
      const pending = pendingReads(cards, remoteReads, Date.now(), batch);
      // Only a host that said it forwards remote read marks gets one: an older host would ignore `machine` and mark a
      // local thread with the same id. Until its status arrives nothing is sent; an older host keeps the reads here.
      const support = client.remoteMarkRead();
      lastCards = cards;
      lastSupport = support;
      if (support !== true) {
        if (support === false && pending.length > 0 && !toldHostWithoutRemoteReads) {
          toldHostWithoutRemoteReads = true;
          remoteReadToast(HOST_WITHOUT_REMOTE_READS_NOTICE);
        }
        return;
      }
      for (const reads of remoteReadCommands(pending, remoteReads, batch))
        // Each finished command makes room for the next pending one (at most MAX_REMOTE_READS_IN_FLIGHT at once).
        void sendRemoteReads(client, remoteReads, reads, remoteReadToast).then(() => current.current());
    };
    current.current = pass;
    const stop = client.subscribe(() => {
      if (client.getSnapshot().state.cards !== lastCards || client.remoteMarkRead() !== lastSupport) pass();
    });
    pass();
    const timer = setInterval(pass, REMOTE_READ_RETRY_MS);
    return () => {
      stop();
      clearInterval(timer);
      if (current.current === pass) current.current = () => {};
    };
  }, [positions, client]);
}

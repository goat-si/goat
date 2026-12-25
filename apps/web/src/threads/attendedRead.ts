// Which reads a person made. A window that marks its open conversation read moves the unread dot and leaves the phone's
// alert alone; the first real input there clears the phone.
import { useEffect } from "react";
import { useClient } from "../host/HostProvider.tsx";
import type { CommandBody } from "../host/wire.ts";
import { isThreadManuallyUnread } from "./useReadBaselines.ts";

const EVERY_MS = 3000;

/** The browser is handling an input of the person right now (a click that opened the conversation, say). */
export const readByPerson = (): boolean => document.hasFocus() && navigator.userActivation?.isActive === true;

/** Sends an attended read on the first input after something arrived in the open conversation, at most every 3 s. */
export function useAttendedRead(key: string | null | undefined): void {
  const client = useClient();
  // ratchet-allow react-effect-hooks -- Listens to window input for as long as a conversation is open.
  useEffect(() => {
    if (!key) return;
    let sent = -1;
    let last = -Infinity;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const send = () => {
      timer = undefined;
      const card = client.getSnapshot().state.cards[key];
      if (!card || card.appliedSeq <= sent || isThreadManuallyUnread(key)) return;
      const { machine, appliedSeq: seq } = card;
      if (machine && client.remoteMarkRead() !== true) return;
      const before = sent;
      sent = seq;
      last = performance.now();
      const failed = () => { if (sent === seq) sent = before; };
      client.command({ type: "mark_read", threadId: card.id, seq, ...(machine ? { machine: { nodeId: machine.nodeId, name: machine.name } } : {}) } as CommandBody)
        .then((r) => { if (!r.ok) failed(); }, failed);
    };
    const input = (event: Event) => {
      if (!event.isTrusted || timer !== undefined || !document.hasFocus() || !client.readAttended()) return;
      const wait = last + EVERY_MS - performance.now();
      if (wait > 0) timer = setTimeout(send, wait); else send();
    };
    const kinds = ["pointerdown", "keydown", "wheel"] as const;
    for (const kind of kinds) window.addEventListener(kind, input, { capture: true, passive: true });
    return () => {
      for (const kind of kinds) window.removeEventListener(kind, input, { capture: true });
      if (timer !== undefined) { clearTimeout(timer); send(); }
    };
  }, [client, key]);
}

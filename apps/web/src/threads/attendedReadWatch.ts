// Sends an attended read on the first input after something arrived in the open conversation, at most every 3 s
// (useAttendedRead loads this with the first input).
import type { HostClient } from "../host/client.ts";
import type { CommandBody } from "../host/wire.ts";
import { isThreadManuallyUnread } from "./useReadBaselines.ts";

const EVERY_MS = 3000;

function attendedReads(client: HostClient, key: string): (seq: number) => void {
  let sent = -1;
  let last = -Infinity;
  let timer: ReturnType<typeof setTimeout> | undefined;
  // What was there at the person's last input. What arrives after it waits for the next one.
  let seen = -1;
  const send = () => {
    timer = undefined;
    const card = client.getSnapshot().state.cards[key];
    if (!card || seen <= sent || isThreadManuallyUnread(key)) return;
    const { machine } = card;
    if (machine && client.remoteMarkRead() !== true) return;
    const before = sent;
    const seq = seen;
    sent = seq;
    last = performance.now();
    const failed = () => { if (sent === seq) sent = before; };
    client.command({ type: "mark_read", threadId: card.id, seq, ...(machine ? { machine: { nodeId: machine.nodeId, name: machine.name } } : {}) } as CommandBody)
      .then((r) => { if (!r.ok) failed(); }, failed);
  };
  return (seq) => {
    seen = seq;
    if (timer !== undefined) return;
    const wait = last + EVERY_MS - performance.now();
    if (wait > 0) timer = setTimeout(send, wait); else send();
  };
}

const conversations = new WeakMap<HostClient, Map<string, (seq: number) => void>>();

/** A window marked the conversation read with nobody there: the next input reads it again, also at the same position. */
export function forgetAttended(client: HostClient, key: string): void {
  conversations.get(client)?.delete(key);
}

/** The person did something in the open conversation, with what was there up to `seq`. */
export function attendedInput(client: HostClient, key: string, seq: number): void {
  let open = conversations.get(client);
  if (!open) conversations.set(client, open = new Map());
  let read = open.get(key);
  if (!read) open.set(key, read = attendedReads(client, key));
  read(seq);
}

// Paired phones (lane R-E over R-D's phones contract): the host's capability (host_status.phones), its phone list
// (subscribe_phones), the pairings waiting for the person and how recent ones ended. One subscription however many
// views watch, renewed only on reconnect. subscribe_phones is sent only while host_status says the host serves phones,
// so a host without them never sees it and the pairing controls stay Planned.
//
// Platform-neutral core (Part 3 slice 5A): the platform passes its machine noun ("Mac", "PC", ...) into the copy that
// names this machine, so no i18n module is imported here.
import type { ClientFrame, HostFrame, PhoneCapacity, PhoneInviteEndReason, PhonePairingOutcome, PhoneRow } from "@goat2/contracts-rs";
import type { HostStatusFeedSource } from "./artifactsFeed.ts";
import type { CommandResult } from "./wire.ts";

export type { HostStatusFeedEvent, HostStatusFeedSource } from "./artifactsFeed.ts";

/** How a pairing shown to the person ended, apart from `full` (see phonesFullMessage); accepted needs no line. */
export const PHONE_PAIRING_OUTCOME_COPY = {
  declined: "Declined. The phone was not paired.",
  expired: "The pairing expired before it was answered.",
} as const;

/** The refusal when this machine already lists the most phones it can; `machineNoun` is the platform's word for it. */
export function phonesFullMessage(machineNoun: string): string {
  return `This ${machineNoun} already has the most devices it can pair. Remove one first.`;
}

/** What a phone command's refusal says to the person; null when it went through. `machineNoun` is read only for the
 * refusal that names this machine. */
export function phoneCommandMessage(result: CommandResult, machineNoun: () => string): string | null {
  if (result.ok) return null;
  switch (result.error?.reason) {
    case "already_answered": return "That pairing was already answered.";
    case "pairing_not_found": return "That pairing is no longer waiting.";
    case "phones_full": return phonesFullMessage(machineNoun());
    // R-D (goat2_mesh_pairing): gone from this host's list, the Pen node has not taken the change yet; the host retries.
    case "phones_not_revoked_at_node": return "Removed here; this machine is still telling its network. The phone can't use it meanwhile.";
    case "not_available": {
      const raw = (result.error?.message ?? "").toLowerCase();
      if (
        raw.includes("pen service is not running") ||
        raw.includes("pen is not running") ||
        raw.includes("did not take the invite")
      ) {
        return "Network service is still starting or stopped on this machine. Wait a moment and try again.";
      }
      if (raw.includes("no relay") && raw.includes("no private or tailscale")) {
        return "No relay or direct route is ready yet. Sign in to a GOAT account or enable Direct Connections in Settings › Machines.";
      }
      if (raw.includes("relays is one a phone may dial")) {
        return "No phone-reachable relay is configured yet. Check your account sign-in or enable Direct Connections.";
      }
      return result.error?.message ?? "Pairing is temporarily unavailable. Try again in a moment.";
    }
    default: return result.error?.message ?? "The host did not take this.";
  }
}

export interface PhonePairing {
  readonly pairingId: string;
  readonly inviteId: string;
  readonly code: string;
  readonly name: string;
  readonly platform: string;
  readonly expiresAt: string;
}
export interface PhonePairingEnd { readonly pairingId: string; readonly inviteId: string | null; readonly outcome: PhonePairingOutcome }
/** An invite of this machine that stopped pairing (phone_invite_ended, #5642): a QR showing it can no longer pair. */
export interface PhoneInviteEnd { readonly inviteId: string; readonly reason: PhoneInviteEndReason }

/** A paired phone checks this computer. Only a window on this computer is told the digits. */
export interface PhoneMachineCheck {
  readonly runId: string;
  readonly phoneName: string;
  readonly code: string;
  /** Unix milliseconds. */
  readonly expiresAt: number;
}

export interface PhonesFeed {
  /** host_status has answered: until then the capability is unknown. */
  readonly known: boolean;
  /** Present when this host serves phones. */
  readonly capacity: PhoneCapacity | null;
  /** The host's whole list, null until it arrives (kept while disconnected). */
  readonly phones: readonly PhoneRow[] | null;
  /** Pairings waiting for the person, oldest first. */
  readonly pairings: readonly PhonePairing[];
  /** The last few endings (newest last), so a view can say how a pairing it showed ended. */
  readonly ended: readonly PhonePairingEnd[];
  /** Invites the host said stopped pairing (newest last, at most 64), so a view drops a QR whose invite ended, also
   * when the end arrived before the answer to its own create_phone_invite. */
  readonly endedInvites: readonly PhoneInviteEnd[];
  /** Bumped by every connection to the host: a QR made under an older connection may have ended unseen meanwhile. */
  readonly connection: number;
  readonly machineCheck: PhoneMachineCheck | null;
  /** The host refused the phones feed (its reason). */
  readonly unavailable: string | null;
}

/** The feed before the host's first answer. */
export const EMPTY_PHONES_FEED: PhonesFeed = { known: false, capacity: null, phones: null, pairings: [], ended: [], endedInvites: [], connection: 0, machineCheck: null, unavailable: null };
const ENDED_KEPT = 8;
// As many as the host keeps for a feed that fell behind (phones.rs INVITE_ENDS_KEPT).
const INVITE_ENDS_KEPT = 64;

export class PhonesFeedController {
  private feed: PhonesFeed = EMPTY_PHONES_FEED;
  private readonly watchers = new Set<(feed: PhonesFeed) => void>();
  private statusSubId: string | null = null;
  private phonesSubId: string | null = null;
  private open = false;

  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: (prefix: string) => string;
  private readonly statusFeed: HostStatusFeedSource | null;
  private stopStatusFeed: (() => void) | null = null;
  constructor(
    send: (frame: ClientFrame) => void,
    nextSubId: (prefix: string) => string,
    statusFeed: HostStatusFeedSource | null = null,
  ) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.statusFeed = statusFeed;
  }

  watch(cb: (feed: PhonesFeed) => void): () => void {
    const first = this.watchers.size === 0;
    if (first && this.statusFeed !== null) {
      // Attach before adding `cb` so synchronous replay updates `this.feed` once before `cb(this.feed)` runs.
      this.stopStatusFeed = this.statusFeed.watch((status, event) => {
        if (status !== null) this.onCapacity(status.phones ?? null);
        else if (event === "error") this.onCapacity(null);
      });
    }
    this.watchers.add(cb);
    if (first && this.statusFeed === null && this.open) this.subscribeStatus();
    cb(this.feed);
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size > 0) return;
      if (this.statusFeed !== null) {
        this.stopStatusFeed?.();
        this.stopStatusFeed = null;
      } else if (this.open && this.statusSubId) {
        this.send({ type: "unsubscribe", subId: this.statusSubId });
      }
      if (this.open && this.phonesSubId) {
        this.send({ type: "unsubscribe", subId: this.phonesSubId });
      }
      this.statusSubId = null;
      this.phonesSubId = null;
      // Unsubscribed, no ending reaches us: the host replays what still waits on the next watch.
      if (this.feed.pairings.length > 0 || this.feed.machineCheck) this.feed = { ...this.feed, pairings: [], machineCheck: null };
    };
  }

  onOpen() {
    this.open = true;
    this.statusSubId = null;
    this.phonesSubId = null;
    // The host replays every waiting pairing on subscribe: drop ours so a reconnect neither loses nor doubles one.
    this.publish({ ...this.feed, pairings: [], machineCheck: null, connection: this.feed.connection + 1 });
    if (this.watchers.size > 0 && this.statusFeed === null) this.subscribeStatus();
  }

  onClosed() {
    this.open = false;
    this.statusSubId = null;
    this.phonesSubId = null;
  }

  /** True when the frame was this feed's. */
  onFrame(frame: HostFrame): boolean {
    const subId = "subId" in frame ? frame.subId : undefined;
    if (subId === undefined || subId === null) return false;
    if (subId === this.statusSubId) {
      if (frame.type === "host_status") this.onCapacity(frame.phones ?? null);
      // A host without the status feed: its phones are unknown, so the controls stay Planned.
      else if (frame.type === "error") this.onCapacity(null);
      return true;
    }
    if (subId !== this.phonesSubId) return false;
    switch (frame.type) {
      case "phones":
        this.publish({ ...this.feed, phones: frame.phones, unavailable: null });
        break;
      case "phone_pairing": {
        const pairing: PhonePairing = { pairingId: frame.pairingId, inviteId: frame.inviteId, code: frame.code, name: frame.name, platform: frame.platform, expiresAt: frame.expiresAt };
        this.publish({ ...this.feed, pairings: [...this.feed.pairings.filter((p) => p.pairingId !== pairing.pairingId), pairing] });
        break;
      }
      case "phone_pairing_ended": {
        const inviteId = this.feed.pairings.find((p) => p.pairingId === frame.pairingId)?.inviteId ?? null;
        this.publish({ ...this.feed, pairings: this.feed.pairings.filter((p) => p.pairingId !== frame.pairingId),
          ended: [...this.feed.ended, { pairingId: frame.pairingId, inviteId, outcome: frame.outcome }].slice(-ENDED_KEPT) });
        break;
      }
      case "phone_invite_ended":
        // A lagged host feed sends the ends it keeps again: one already known changes nothing.
        if (!this.feed.endedInvites.some((e) => e.inviteId === frame.inviteId)) {
          this.publish({ ...this.feed, endedInvites: [...this.feed.endedInvites, { inviteId: frame.inviteId, reason: frame.reason }].slice(-INVITE_ENDS_KEPT) });
        }
        break;
      case "machine_check_code": {
        const { runId, phoneName, code, expiresAt } = frame;
        this.publish({ ...this.feed, machineCheck: { runId, phoneName, code, expiresAt: Number(expiresAt) } });
        break;
      }
      case "machine_check_ended":
        if (this.feed.machineCheck?.runId === frame.runId) this.publish({ ...this.feed, machineCheck: null });
        break;
      case "error":
        this.publish({ ...this.feed, pairings: [], machineCheck: null, unavailable: frame.message || frame.code });
        break;
      default:
        break;
    }
    return true;
  }

  private onCapacity(capacity: PhoneCapacity | null) {
    const was = this.feed.capacity;
    if (capacity !== null && this.phonesSubId === null && this.open) {
      this.phonesSubId = this.nextSubId("phones");
      this.send({ type: "subscribe_phones", subId: this.phonesSubId });
    } else if (capacity === null && this.phonesSubId !== null) {
      if (this.open) this.send({ type: "unsubscribe", subId: this.phonesSubId });
      this.phonesSubId = null;
    }
    if (this.feed.known && was?.max === capacity?.max && (was === null) === (capacity === null)) return;
    this.publish(capacity === null
      ? { ...this.feed, known: true, capacity: null, phones: null, pairings: [], unavailable: null }
      : { ...this.feed, known: true, capacity });
  }

  private subscribeStatus() {
    this.statusSubId = this.nextSubId("phones-status");
    this.send({ type: "subscribe_host_status", subId: this.statusSubId });
  }

  private publish(feed: PhonesFeed) {
    this.feed = feed;
    for (const cb of this.watchers) cb(feed);
  }
}

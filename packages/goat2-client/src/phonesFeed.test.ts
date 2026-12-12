// Phones feed core (Part 3 slice 5A): the capability gate, replay after reconnect, endings and refusal copy,
// driven through structural ports only (no web transport, no i18n).
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import type { CommandResult } from "./wire.ts";
import {
  PHONE_PAIRING_OUTCOME_COPY,
  PhonesFeedController,
  phoneCommandMessage,
  phonesFullMessage,
  type HostStatusFeedEvent,
  type PhonesFeed,
} from "./phonesFeed.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";

const status = (subId: string, phones?: { max: number }): HostFrame => ({ type: "host_status", subId,
  pressure: { level: "ok", since: "2026-11-30T00:00:00Z", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
  disk: { level: "ok", since: "2026-11-30T00:00:00Z", availableBytes: 0, totalBytes: 0 },
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null }, ...(phones ? { phones } : {}) });
const pairing = (subId: string, pairingId: string): HostFrame => ({ type: "phone_pairing", subId, pairingId, inviteId: "inviteinviteinv1",
  code: "482913", name: "iPhone", platform: "iOS", expiresAt: "2026-11-30T00:10:00Z" });
const refused = (reason: string, message = ""): CommandResult =>
  ({ type: "command_result", reqId: "r", ok: false, error: { code: "refused", reason, message, retryable: false } }) as unknown as CommandResult;

function setup() {
  const sent: ClientFrame[] = [];
  let n = 0;
  const feed = new PhonesFeedController((f) => sent.push(f), (p) => `${p}-${++n}`);
  let last: PhonesFeed | null = null;
  feed.watch((f) => { last = f; });
  const subOf = (type: string) => (sent.filter((f) => f.type === type).at(-1) as { subId: string } | undefined)?.subId;
  return { sent, feed, subOf, last: () => last! };
}

describe("PhonesFeedController", () => {
  it("subscribes to phones only once host_status says the host serves them", () => {
    const { sent, feed, subOf, last } = setup();
    feed.onOpen();
    feed.onFrame(status(subOf("subscribe_host_status")!));
    expect(sent.map((f) => f.type)).toEqual(["subscribe_host_status"]);
    expect(last()).toMatchObject({ known: true, capacity: null });
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    expect(sent.map((f) => f.type)).toEqual(["subscribe_host_status", "subscribe_phones"]);
  });

  it("drops waiting pairings on reconnect, keeps endings with their invite, and ignores stale frames", () => {
    const { feed, subOf, last } = setup();
    feed.onOpen();
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    const phonesSub = subOf("subscribe_phones")!;
    feed.onFrame(pairing(phonesSub, "a".repeat(26)));
    feed.onFrame({ type: "phone_pairing_ended", subId: phonesSub, pairingId: "a".repeat(26), outcome: "declined" } as HostFrame);
    expect(last().ended).toEqual([{ pairingId: "a".repeat(26), inviteId: "inviteinviteinv1", outcome: "declined" }]);
    feed.onFrame(pairing(phonesSub, "b".repeat(26)));
    feed.onClosed();
    feed.onOpen();
    expect(last().pairings).toEqual([]);
    expect(feed.onFrame(pairing(phonesSub, "b".repeat(26)))).toBe(false);
  });

  it("follows a structural host-status source and replays it before the first watcher sees the feed", () => {
    const sent: ClientFrame[] = [];
    const statusFrame = status("s", { max: 4 }) as HostStatusFrame;
    let stopped = false;
    const source = { watch(cb: (s: HostStatusFrame | null, e: HostStatusFeedEvent) => void) { cb(statusFrame, "status"); return () => { stopped = true; }; } };
    const feed = new PhonesFeedController((f) => sent.push(f), (p) => p + "-1", source);
    feed.onOpen();
    const seen: PhonesFeed[] = [];
    const stop = feed.watch((f) => seen.push(f));
    expect(seen).toHaveLength(1);
    expect(seen[0]).toMatchObject({ known: true, capacity: { max: 4 } });
    expect(sent.map((f) => f.type)).toEqual(["subscribe_phones"]);
    stop();
    expect(stopped).toBe(true);
    expect(sent.map((f) => f.type)).toEqual(["subscribe_phones", "unsubscribe"]);
  });
});

describe("phone refusal copy", () => {
  it("names the machine the platform passes in", () => {
    expect(phonesFullMessage("Mac")).toBe("This Mac already has the most devices it can pair. Remove one first.");
    expect(phoneCommandMessage(refused("phones_full"), () => "PC")).toBe("This PC already has the most devices it can pair. Remove one first.");
    expect(PHONE_PAIRING_OUTCOME_COPY.declined).toBe("Declined. The phone was not paired.");
  });

  it("maps known refusals and falls back to the host's message", () => {
    const noun = () => { throw new Error("the machine noun is only read for phones_full"); };
    expect(phoneCommandMessage({ type: "command_result", reqId: "r", ok: true } as unknown as CommandResult, noun)).toBeNull();
    expect(phoneCommandMessage(refused("already_answered"), noun)).toBe("That pairing was already answered.");
    expect(phoneCommandMessage(refused("other", "Nope."), noun)).toBe("Nope.");
    expect(
      phoneCommandMessage(
        refused("not_available", "this machine has no relay a phone may dial and no private or Tailscale address"),
        noun,
      ),
    ).toContain("No relay or direct route is ready yet");
    expect(
      phoneCommandMessage(refused("not_available", "Pen is not running on this machine"), noun),
    ).toContain("still starting");
  });
});

describe("invite ends (#5642)", () => {
  const ended = (subId: string, inviteId: string, reason: string): HostFrame =>
    ({ type: "phone_invite_ended", subId, inviteId, reason }) as HostFrame;

  it("keeps the ends the host announces, once each and at most 64, newest last", () => {
    const { feed, subOf, last } = setup();
    feed.onOpen();
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    const phonesSub = subOf("subscribe_phones")!;
    feed.onFrame(ended(phonesSub, "AAAAAAAAAAAAAAAA", "replaced"));
    feed.onFrame(ended(phonesSub, "AAAAAAAAAAAAAAAA", "replaced"));
    feed.onFrame(ended(phonesSub, "BBBBBBBBBBBBBBBB", "a-reason-from-a-newer-host"));
    expect(last().endedInvites).toEqual([
      { inviteId: "AAAAAAAAAAAAAAAA", reason: "replaced" },
      { inviteId: "BBBBBBBBBBBBBBBB", reason: "a-reason-from-a-newer-host" },
    ]);
    for (let i = 0; i < 70; i += 1) feed.onFrame(ended(phonesSub, String(i).padStart(16, "0"), "expired"));
    expect(last().endedInvites).toHaveLength(64);
    expect(last().endedInvites.at(-1)?.inviteId).toBe("0000000000000069");
  });

  it("counts connections, so a view can tell a QR made before a reconnect", () => {
    const { feed, last } = setup();
    feed.onOpen();
    const first = last().connection;
    feed.onClosed();
    feed.onOpen();
    expect(last().connection).toBe(first + 1);
  });
});

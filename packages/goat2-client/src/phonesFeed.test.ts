import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import {
  PhonesFeedController,
  type PhonesFeed,
} from "./phonesFeed.ts";

const status = (subId: string, phones?: { max: number }): HostFrame => ({ type: "host_status", subId,
  pressure: { level: "ok", since: "2026-11-30T00:00:00Z", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
  disk: { level: "ok", since: "2026-11-30T00:00:00Z", availableBytes: 0, totalBytes: 0 },
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null }, ...(phones ? { phones } : {}) });
const pairing = (subId: string, pairingId: string): HostFrame => ({ type: "phone_pairing", subId, pairingId, inviteId: "inviteinviteinv1",
  code: "482913", name: "iPhone", platform: "iOS", expiresAt: "2026-11-30T00:10:00Z" });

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

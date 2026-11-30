// Phones feed (lane R-E slice H): the capability gate, the host's replay after a reconnect, and endings.
import { describe, expect, it } from "vitest";
import type { HostFrame } from "@goat2/contracts-rs";
import { PhonesFeedController, phoneCommandMessage, type PhonesFeed } from "./phones.ts";
import type { ClientFrame } from "./wire.ts";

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
  it("subscribes to phones only once host_status says the host serves them", () => {
    const { sent, feed, subOf, last } = setup();
    feed.onOpen();
    feed.onFrame(status(subOf("subscribe_host_status")!));
    expect(sent.map((f) => f.type)).toEqual(["subscribe_host_status"]);
    expect(last()).toMatchObject({ known: true, capacity: null });
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    expect(sent.map((f) => f.type)).toEqual(["subscribe_host_status", "subscribe_phones"]);
    // A repeated status changes nothing and sends nothing.
    const before = last();
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    expect(last()).toBe(before);
    expect(sent).toHaveLength(2);
  });

  it("drops waiting pairings on reconnect and shows what the host replays, without doubles", () => {
    const { feed, subOf, last } = setup();
    feed.onOpen();
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    feed.onFrame(pairing(subOf("subscribe_phones")!, "a".repeat(26)));
    feed.onFrame(pairing(subOf("subscribe_phones")!, "b".repeat(26)));
    expect(last().pairings.map((p) => p.pairingId)).toEqual(["a".repeat(26), "b".repeat(26)]);
    feed.onClosed();
    feed.onOpen();
    expect(last().pairings).toEqual([]);
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    // Only b still waits on the host; a stale frame from the old subscription is ignored.
    expect(feed.onFrame(pairing("phones-2", "a".repeat(26)))).toBe(false);
    feed.onFrame(pairing(subOf("subscribe_phones")!, "b".repeat(26)));
    expect(last().pairings.map((p) => p.pairingId)).toEqual(["b".repeat(26)]);
  });

  it("records how a pairing ended with the invite it used", () => {
    const { feed, subOf, last } = setup();
    feed.onOpen();
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    feed.onFrame(pairing(subOf("subscribe_phones")!, "c".repeat(26)));
    feed.onFrame({ type: "phone_pairing_ended", subId: subOf("subscribe_phones")!, pairingId: "c".repeat(26), outcome: "declined" });
    expect(last().pairings).toEqual([]);
    expect(last().ended).toEqual([{ pairingId: "c".repeat(26), inviteId: "inviteinviteinv1", outcome: "declined" }]);
  });

  it("unsubscribes and clears the list when the host stops serving phones", () => {
    const { sent, feed, subOf, last } = setup();
    feed.onOpen();
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    const phonesSub = subOf("subscribe_phones")!;
    feed.onFrame({ type: "phones", subId: phonesSub, phones: [{ id: "d".repeat(26), name: "iPhone", platform: "iOS", pairedAt: "2026-11-30T00:00:00Z", connected: false }] });
    feed.onFrame(status(subOf("subscribe_host_status")!));
    expect(sent.at(-1)).toEqual({ type: "unsubscribe", subId: phonesSub });
    expect(last()).toMatchObject({ capacity: null, phones: null });
  });

  it("forgets waiting pairings when the last watcher leaves, so a return shows only what the host replays", () => {
    const sent: ClientFrame[] = [];
    let n = 0;
    const feed = new PhonesFeedController((f) => sent.push(f), (p) => `${p}-${++n}`);
    const subOf = (type: string) => (sent.filter((f) => f.type === type).at(-1) as { subId: string } | undefined)?.subId;
    feed.onOpen();
    let last: PhonesFeed | null = null;
    const stop = feed.watch((f) => { last = f; });
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    feed.onFrame(pairing(subOf("subscribe_phones")!, "a".repeat(26)));
    feed.onFrame(pairing(subOf("subscribe_phones")!, "b".repeat(26)));
    stop();
    // Meanwhile a ended on the host; on return it replays only b.
    feed.watch((f) => { last = f; });
    expect(last!.pairings).toEqual([]);
    feed.onFrame(status(subOf("subscribe_host_status")!, { max: 8 }));
    feed.onFrame(pairing(subOf("subscribe_phones")!, "b".repeat(26)));
    expect(last!.pairings.map((p) => p.pairingId)).toEqual(["b".repeat(26)]);
  });
});

describe("phoneCommandMessage", () => {
  const refused = (reason: string, message = "host text") => ({ type: "command_result" as const, reqId: "r", ok: false, error: { code: "unavailable" as const, reason, message, retryable: true } });
  it("says a remove the Pen node has not taken yet is done here and still being told", () => {
    expect(phoneCommandMessage(refused("phones_not_revoked_at_node"))).toBe("Removed here; this machine is still telling its network. The phone can't use it meanwhile.");
  });
  it("keeps the host's text for reasons it does not know, and nothing for success", () => {
    expect(phoneCommandMessage(refused("something_new", "The host's own words."))).toBe("The host's own words.");
    expect(phoneCommandMessage({ type: "command_result", reqId: "r", ok: true, value: {} })).toBeNull();
  });
});

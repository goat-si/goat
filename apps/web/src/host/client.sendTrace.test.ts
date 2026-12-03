import { describe, expect, it } from "vitest";
import { setup, tick } from "./client.test-utils.ts";
import { readSendTrace, sendTraceDigest } from "./sendTrace.ts";

describe("client send trace", () => {
  it("records the offline flush gate", async () => {
    const { client } = setup("never");
    client.sendMessage({ botId: "main" }, "hello", "followup");
    await tick(5);
    const id = client.getSnapshot().outbox[0]!.clientRequestId;
    expect(readSendTrace().findLast((event) => event.requestDigest === sendTraceDigest(id) && event.stage === "flush_gate")).toMatchObject({ connectionOpen: false, cardsCaughtUp: false });
  });
  it("records scoped resets, replay gates and a fenced target without exposing machine ids", async () => {
    const { client, fake } = setup();
    await tick(5);
    const state = client.getSnapshot().state;
    const subId = state.cardsSubId!;
    const emit = (frame: unknown) => (fake as unknown as { emit: (f: unknown) => void }).emit(frame);
    const before = state.cardsResets ?? 0;
    emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: "e2", machine: { nodeId: "private-machine", name: "private-name" } });
    const card = client.getSnapshot().state.cards["t-main"]!;
    emit({ type: "card_changed", subId, card: { ...card, fenced: { at: "2026-12-03T00:00:00Z", reason: "store_error" }, cardSeq: card.cardSeq + 10000 } });
    await tick(5);
    const entry = client.sendMessage({ threadId: "t-main" }, "private message", "followup");
    const events = readSendTrace();
    expect(events.findLast((event) => event.stage === "cards_reset")).toMatchObject({ resetCount: before + 1, machineDigest: sendTraceDigest("private-machine") });
    expect(events.findLast((event) => event.requestDigest === sendTraceDigest(entry.clientRequestId) && event.stage === "flush_gate")).toMatchObject({ connectionOpen: true, cardsCaughtUp: true, machinesReplayingCount: 1, machinesReplayingDigests: [sendTraceDigest("private-machine")] });
    expect(events.findLast((event) => event.requestDigest === sendTraceDigest(entry.clientRequestId) && event.stage === "target_fence")).toMatchObject({ targetResolved: true, targetFenced: true });
    expect(JSON.stringify(events)).not.toContain("private-machine");
    expect(JSON.stringify(events)).not.toContain("private message");
  });
});

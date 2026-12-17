import { describe, expect, it, vi } from "vite-plus/test";

const expo = vi.hoisted(() => ({ module: null as unknown }));
vi.mock("../native/lazyNativeModules", () => ({ loadExpo: async () => ({ requireOptionalNativeModule: () => expo.module }) }));
import { createBoardCoreSession, parseBoardPatch, parseNativeResult, resolveBoardCoreNative, type BoardCoreNative } from "./board-core";

const scope = { accountGeneration: 1, environmentId: "e", machineId: "local", boardId: "b", epoch: "v" };
const patch = { scope, fromRevision: 0, revision: 1, full: true,
  summary: { revision: 1, boardId: "b", epoch: "v", highWaterSeq: 1, knownHighWaterSeq: 1, retainedFromSeq: 0, lastReadSeq: 0, unreadCount: 1, readOnly: false, tombstoned: false, membershipGeneration: 1, activeCount: 1, heldEventCount: 1, attentionCount: 1, goal: { title: "goal", line: "line" } },
  outcomes: [{ id: "o", text: "outcome", index: 0 }], removedOutcomeIds: [],
  attention: [{ rootEventId: "id", highest: "ask", firstSeq: 1, latestSeq: 1, entries: [{ eventId: "id", seq: 1, kind: "ask", author: { type: "person" } }] }], removedAttentionRootIds: [],
  events: [{ seq: 1, eventId: "id", author: { type: "person" }, kind: "ask", text: "hello", to: [], broadcast: true, rootEventId: "id", hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], createdAt: "now" }], removedEventIds: [], receipts: [], members: [], removedMemberIds: [] };
const good = { ok: true, value: patch };
const native: BoardCoreNative = { attachBoard: () => good, applyBoard: () => ({ ok: true, value: { revision: 2, applied: true } }), drainBoard: () => good, markBoardRead: () => ({ ok: true, value: false }), detachBoard: () => ({ ok: true, value: true }) };

describe("board native boundary", () => {
  it("accepts the dictionary fields emitted by the Swift bridge", () => {
    const swiftPatch = {
      scope, fromRevision: 0, revision: 3, full: true,
      summary: { revision: 3, boardId: "b", epoch: "v", ownerThreadId: "owner", highWaterSeq: 14, knownHighWaterSeq: 14, retainedFromSeq: 1, frozenNewAfterSeq: 13, lastReadSeq: 13, unreadCount: 1, readOnly: false, tombstoned: false, viewerMemberId: "member", joinedAtSeq: 1, membershipGeneration: 2, activeCount: 1, planRevision: 3, goal: { title: "goal", line: "line" }, lastEventAt: "now", heldEventCount: 1, attentionCount: 1 },
      outcomes: [{ id: "o", text: "result", index: 0 }], removedOutcomeIds: [],
      attention: [{ rootEventId: "id", highest: "ask", firstSeq: 14, latestSeq: 14, entries: [{ eventId: "id", seq: 14, kind: "ask", author: { type: "member", memberId: "member" } }] }], removedAttentionRootIds: [],
      events: [{ seq: 14, eventId: "id", author: { type: "member", memberId: "member" }, kind: "other", otherKind: "future", text: "hello", to: ["owner"], broadcast: false, replyTo: "parent", rootEventId: "id", hop: 1, membershipGeneration: 2, urgent: false, attachmentIds: ["a"], untrustedSource: "remote", createdAt: "now", system: { type: "member_left", memberId: "member", membershipGeneration: 2 } }], removedEventIds: [],
      receipts: [{ eventId: "id", memberId: "member", state: "read", updatedAt: "now" }],
      members: [{ memberId: "member", threadKey: "thread", origin: "explicit_join", membershipGeneration: 2, joinedAtSeq: 1, active: true, lastReadSeq: 13, trustPartition: "external" }], removedMemberIds: [],
    };
    expect(parseBoardPatch(swiftPatch)).toBe(swiftPatch);
  });
  it("checks v2 channels, member state and outcome fields when present", () => {
    const release = { name: "release", archived: false, subscribers: ["m"], createdAt: "now", eventCount: 1, unreadCount: 1, attentionCount: 1 };
    const v2 = { ...patch, summary: { ...patch.summary, channelsRevision: 3 }, channels: [release], removedChannelNames: [],
      members: [{ memberId: "m", threadKey: "worker", origin: "implicit_child", membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 0, trustPartition: "personal", alias: "build", hostName: "machine", channels: ["release"], status: "working", muted: false, lastPostSeq: 1 }],
      events: [{ ...patch.events[0], channel: "release", outcomeId: "o" }],
      outcomes: [{ ...patch.outcomes[0], status: "needs_you", latestSeq: 1, channel: "release", members: ["m"], hostNames: ["machine"] }] };
    expect(parseBoardPatch(v2)).toBe(v2);
    for (const invalid of [{ channels: [{ ...release, subscribers: [2] }] }, { outcomes: [{ ...v2.outcomes[0], status: "active" }] }, { members: [{ ...v2.members[0], muted: 1 }] }]) {
      expect(parseNativeResult({ ok: true, value: { ...v2, ...invalid } }, parseBoardPatch).ok).toBe(false);
    }
  });
  it("returns the original full patch and typed results", () => {
    const session = createBoardCoreSession(native);
    expect(session.attach(scope, "{}")).toEqual(good);
    expect(parseBoardPatch(patch)).toBe(patch);
    expect(session.apply(scope, "{}")).toEqual({ ok: true, value: { revision: 2, applied: true } });
    expect(session.markRead(scope, 1)).toEqual({ ok: true, value: false });
    expect(createBoardCoreSession({ ...native, drainBoard: () => ({ ok: true, value: null }) }).drain(scope, 0)).toEqual({ ok: true, value: null });
  });
  it("refuses malformed nested data and native results", () => {
    for (const bad of [null, {}, { ...patch, summary: { ...patch.summary, goal: { title: 1 } } }, { ...patch, events: [{ ...patch.events[0], author: { type: "member" } }] }, { ...patch, attention: [{ ...patch.attention[0], highest: "bogus" }] }, { ...patch, outcomes: [{ id: "a", text: "b", index: -1 }] }]) {
      expect(parseNativeResult({ ok: true, value: bad }, parseBoardPatch)).toEqual({ ok: false, rejection: { code: "invalid_json", message: "native board result has an invalid shape" } });
    }
    expect(parseNativeResult({ ok: false, rejection: { code: "bogus", message: "x" } }, parseBoardPatch).ok).toBe(false);
  });
  it("disables absent or incomplete modules", async () => {
    expo.module = null; expect(await resolveBoardCoreNative()).toBeNull();
    expo.module = { attachBoard() {} }; expect(await resolveBoardCoreNative()).toBeNull();
    expo.module = native; expect(await resolveBoardCoreNative()).toBe(native);
  });
  it("passes refusals through and catches native throws", () => {
    const refusal = { ok: false, rejection: { code: "revision_gap", message: "gap" } };
    expect(createBoardCoreSession({ ...native, attachBoard: () => refusal }).attach(scope, "{}")).toEqual(refusal);
    const resync = { ok: false, rejection: { code: "resync_required", message: "read again" } };
    expect(createBoardCoreSession({ ...native, applyBoard: () => resync }).apply(scope, "{}")).toEqual(resync);
    expect(createBoardCoreSession({ ...native, attachBoard: () => { throw Error("boom"); } }).attach(scope, "{}")).toEqual({ ok: false, rejection: { code: "invalid_json", message: "Error: boom" } });
  });
});

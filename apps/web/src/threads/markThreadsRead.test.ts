import { beforeEach, describe, expect, it } from "vitest";
import type { CommandBody, CommandResult, ThreadCard } from "../host/wire.ts";
import { UiStore, type UiState } from "../ui-state/uiState.ts";
import { markThreadsRead } from "./markThreadsRead.ts";
import { ReadVisits, excerptKey, type ReadPosition } from "./readState.ts";
import { getManualUnreadThreadIds, markThreadUnread, resetManualUnreadForTests } from "./useReadBaselines.ts";

const card = (id: string, extra: Partial<ThreadCard> = {}) =>
  ({ id, appliedSeq: 5, latestAnswerExcerpt: "Done.", unread: true, ...extra }) as unknown as ThreadCard;
const at = (seq: number): ReadPosition => ({ seq, excerpt: excerptKey("Done.") });
const ok = { type: "command_result", ok: true } as CommandResult;
const refusal = (code: string, reason: string) => ({ type: "command_result", ok: false, error: { code, reason, message: "" } }) as unknown as CommandResult;
const refused = refusal("internal", "internal");

function setup(cards: readonly ThreadCard[], state: Partial<UiState> = { hostReadState: true }, batch = false) {
  const store = new UiStore(state, null);
  const sent: Array<{ body: CommandBody; timeoutMs: number | undefined; answer: (result: CommandResult) => void }> = [];
  const byId = Object.fromEntries(cards.map((c) => [c.id, c]));
  let updates = 0;
  store.subscribe(() => { updates += 1; });
  const visits = new ReadVisits<ReadPosition>();
  const client = {
    getSnapshot: () => ({ state: { cards: byId } }),
    markReadMany: () => batch,
    readAttended: () => true,
    command: (body: CommandBody, _id?: string, options?: { timeoutMs?: number }) =>
      new Promise<CommandResult>((answer) => { sent.push({ body, timeoutMs: options?.timeoutMs, answer }); }),
  } as unknown as Parameters<typeof markThreadsRead>[0]["client"];
  const mark = (ids: readonly string[], attended?: boolean) => markThreadsRead({ client, visits, readPositions: store.get().readPositions, setUi: store.set }, ids, attended);
  return { store, sent, byId, mark, updates: () => updates };
}

beforeEach(() => resetManualUnreadForTests());

describe("markThreadsRead", () => {
  it("rolls back exactly the refused threads, in one update", async () => {
    const t = setup(["a", "b", "c", "d"].map((id) => card(id)), { hostReadState: true, readPositions: { b: at(2) } });
    const done = t.mark(["a", "b", "c", "d"]);
    expect(t.updates()).toBe(1);
    expect(t.store.get().readPositions).toEqual({ a: at(5), b: at(5), c: at(5), d: at(5) });
    t.sent.forEach(({ answer }, i) => answer(i === 1 || i === 2 ? refused : ok));
    expect([...(await done)]).toEqual(["b", "c"]);
    expect(t.store.get().readPositions).toEqual({ a: at(5), b: at(2), d: at(5) });
    expect(t.updates()).toBe(2);
  });

  it("sends one batch where the host takes it and rolls back only the threads it names", async () => {
    const t = setup(["a", "b", "c"].map((id) => card(id)), { hostReadState: true }, true);
    const done = t.mark(["a", "b", "c"]);
    expect(t.sent.map(({ body }) => body)).toEqual([
      { type: "mark_read_many", entries: ["a", "b", "c"].map((threadId) => ({ threadId, seq: 5 })) },
    ]);
    const failed = [{ threadId: "b", code: "not_found", reason: "thread_not_found" }];
    t.sent[0]!.answer({ ...ok, value: { markReadMany: { failed } } } as unknown as CommandResult);
    expect([...(await done)]).toEqual(["b"]);
    expect(t.store.get().readPositions).toEqual({ a: at(5), c: at(5) });
    expect(t.updates()).toBe(2);
  });

  it("says so when no person made the read", async () => {
    for (const batch of [true, false]) {
      const t = setup(["a", "b"].map((id) => card(id)), { hostReadState: true }, batch);
      void t.mark(["a", "b"], false);
      expect(t.sent.map(({ body }) => (body as { attended?: boolean }).attended)).toEqual(batch ? [false] : [false, false]);
      void t.mark(["a"]);
      expect("attended" in t.sent.at(-1)!.body).toBe(false);
    }
  });

  it("rolls everything back when the connection is gone", async () => {
    const t = setup([card("a"), card("b")]);
    const done = t.mark(["a", "b"]);
    for (const { answer } of t.sent) answer(refusal("unavailable", "not_connected"));
    expect((await done).size).toBe(2);
    expect(t.store.get().readPositions).toEqual({});
  });

  it("brings back a read the host never answered, and gives a batch time for all its reads", async () => {
    const one = setup([card("a")]);
    const single = one.mark(["a"]);
    expect(one.sent[0]!.timeoutMs).toBe(15_000);
    one.sent[0]!.answer(refusal("unknown_outcome", "no_answer"));
    expect([...(await single)]).toEqual(["a"]);
    expect(one.store.get().readPositions).toEqual({});
    const ids = Array.from({ length: 2000 }, (_, i) => "t" + i);
    const many = setup(ids.map((id) => card(id)));
    void many.mark(ids);
    expect(new Set(many.sent.map(({ timeoutMs }) => timeoutMs))).toEqual(new Set([54_980]));
  });

  it("keeps a newer confirmed read when the older read of the batch is refused", async () => {
    const t = setup([card("a"), card("b")]);
    const batch = t.mark(["a", "b"]);
    t.byId.a = card("a", { appliedSeq: 8 });
    const opened = t.mark(["a"]);
    t.sent[2]!.answer(ok);
    expect((await opened).size).toBe(0);
    t.sent[0]!.answer(refused);
    t.sent[1]!.answer(ok);
    expect([...(await batch)]).toEqual(["a"]);
    expect(t.store.get().readPositions).toEqual({ a: at(8), b: at(5) });
  });

  it("gives a refused thread its manual unread mark back, unless a newer read has taken over", async () => {
    markThreadUnread("a");
    markThreadUnread("b");
    const t = setup([card("a"), card("b")]);
    const batch = t.mark(["a", "b"]);
    expect(getManualUnreadThreadIds().size).toBe(0);
    const opened = t.mark(["b"]);
    t.sent[0]!.answer(refused);
    t.sent[1]!.answer(refused);
    await batch;
    expect([...getManualUnreadThreadIds()]).toEqual(["a"]);
    t.sent[2]!.answer(ok);
    await opened;
    expect([...getManualUnreadThreadIds()]).toEqual(["a"]);
  });

  it("leaves a thread the person marked unread meanwhile alone", async () => {
    const t = setup([card("a")]);
    const done = t.mark(["a"]);
    markThreadUnread("a");
    t.store.set({ readPositions: {} });
    t.sent[0]!.answer(ok);
    await done;
    expect(t.store.get().readPositions).toEqual({});
    expect([...getManualUnreadThreadIds()]).toEqual(["a"]);
  });

  it("without host read state keeps the first-seen answer until the host took the read", async () => {
    const t = setup([card("a"), card("b")], { firstSeenAnswers: { a: "", b: "", other: "" } });
    const done = t.mark(["a", "b"]);
    expect(t.store.get().firstSeenAnswers).toEqual({ a: "", b: "", other: "" });
    t.sent[0]!.answer(ok);
    t.sent[1]!.answer(refused);
    await done;
    expect(t.store.get()).toMatchObject({ hostReadState: true, readPositions: { a: at(5) }, firstSeenAnswers: { b: "", other: "" } });
    expect(t.updates()).toBe(2);
  });

  it("lets the local positions stand on a host that does not serve read state", async () => {
    const t = setup([card("a")], {});
    const done = t.mark(["a"]);
    t.sent[0]!.answer(refusal("unavailable", "not_available"));
    expect((await done).size).toBe(0);
    expect(t.store.get().readPositions).toEqual({ a: at(5) });
    expect(t.store.get().hostReadState).toBeUndefined();
  });

  it("with nothing to mark it changes nothing, and a remote thread whose card is gone failed", async () => {
    const t = setup([]);
    const goneRemote = ":remote:" + JSON.stringify(["air", "t"]);
    expect([...(await t.mark(["gone", goneRemote]))]).toEqual([goneRemote]);
    expect(t.updates()).toBe(0);
    expect(t.sent).toHaveLength(0);
  });
});

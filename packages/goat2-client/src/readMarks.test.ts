import { describe, expect, it } from "vitest";
import type { CommandBody, CommandResult } from "./wire.ts";
import { sendReadMarkBatch, sendReadMarks } from "./readMarks.ts";

type Sent = { type: string; threadId?: string; entries?: Array<{ threadId: string; seq: number }>; machine?: unknown };
const now = (batch: boolean) => ({ batch, timeoutMs: 15_000 });
const marks = (n: number) => Array.from({ length: n }, (_, i) => ({ threadId: "t" + i, seq: i + 1 }));
const refusal = (code: string, reason: string) =>
  ({ type: "command_result", reqId: "r", ok: false, error: { code, reason, message: "", retryable: false } }) as CommandResult;
const marked = (failed: Array<{ threadId: string; code: string; reason: string }> = []) =>
  ({ type: "command_result", reqId: "r", ok: true, value: { markReadMany: { failed } } }) as CommandResult;
const done = { type: "command_result", reqId: "r", ok: true } as CommandResult;

function host(answer: (body: Sent) => CommandResult) {
  const sent: Sent[] = [];
  let open = 0;
  const load = { most: 0 };
  return {
    sent, load,
    command: async (body: CommandBody) => {
      sent.push(body as unknown as Sent);
      load.most = Math.max(load.most, ++open);
      await Promise.resolve();
      open -= 1;
      return answer(body as unknown as Sent);
    },
  };
}

describe("sendReadMarks", () => {
  it("sends one command for up to 500 threads and splits a longer list", async () => {
    const h = host(() => marked());
    expect(await sendReadMarks(h, marks(500), now(true))).toEqual(marks(500).map(() => null));
    expect(h.sent.map((b) => b.entries?.length)).toEqual([500]);
    h.sent.length = 0;
    expect(await sendReadMarks(h, marks(1001), now(true))).toHaveLength(1001);
    expect(h.sent.map((b) => b.entries?.length)).toEqual([500, 500, 1]);
  });

  it("reports only the threads that failed", async () => {
    const h = host(() => marked([{ threadId: "t1", code: "not_found", reason: "thread_not_found" }]));
    const errors = await sendReadMarks(h, marks(3), now(true));
    expect(errors.map((e) => e?.reason ?? null)).toEqual([null, "thread_not_found", null]);
  });

  it("sends every single mark at once to a host without the batch, so none is held back when the page closes", async () => {
    const h = host((b) => (b.threadId === "t2" ? refusal("not_found", "thread_not_found") : done));
    const errors = await sendReadMarks(h, marks(20), now(false));
    expect(h.sent.every((b) => b.type === "mark_read")).toBe(true);
    expect(h.sent).toHaveLength(20);
    expect(h.load.most).toBe(20);
    expect(errors.map((e) => e !== null)).toEqual(marks(20).map((m) => m.threadId === "t2"));
  });

  it("falls back to single marks when the batch itself is refused", async () => {
    const h = host((b) => (b.type === "mark_read_many" ? refusal("invalid_request", "bad_frame") : done));
    expect(await sendReadMarks(h, marks(3), now(true))).toEqual([null, null, null]);
    expect(h.sent.map((b) => b.type)).toEqual(["mark_read_many", "mark_read", "mark_read", "mark_read"]);
  });

  it("keeps a connection failure for every mark instead of sending them one by one", async () => {
    const h = host(() => refusal("unavailable", "not_connected"));
    const errors = await sendReadMarks(h, marks(3), now(true));
    expect(errors.map((e) => e?.reason)).toEqual(["not_connected", "not_connected", "not_connected"]);
    expect(h.sent).toHaveLength(1);
  });

  it("never takes an ok without a per-thread result as marked", async () => {
    const errors = await sendReadMarkBatch(host(() => done), marks(2));
    expect(errors).not.toBe("refused");
    expect((errors as Array<{ code: string } | null>).map((e) => e?.code)).toEqual(["unknown_outcome", "unknown_outcome"]);
  });
});

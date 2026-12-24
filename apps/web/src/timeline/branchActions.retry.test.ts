// A rewind whose answer was lost may have run: sending the same edit again uses the same request key, so the machine
// that owns the thread answers with the first result instead of making a second version.
import { beforeEach, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { executeRewindBranch } from "./branchActions.ts";

vi.mock("../components/ui/toast.tsx", () => ({ toastManager: { add: vi.fn() } }));

type Reply = { ok: boolean; value?: object; error?: { reason: string; message: string } };
const replies: Array<Reply | Error> = [];
const keys: Array<string | undefined> = [];
const client = {
  rewindBranch: vi.fn(async (_input: object, key?: string) => {
    keys.push(key);
    const reply = replies.shift();
    if (reply instanceof Error) throw reply;
    return reply;
  }),
} as unknown as HostClient;
const send = (newText: string) => executeRewindBranch({ client, threadId: "t", targetRunId: "r-1", newText });
const lost: Reply = { ok: false, error: { reason: "unknown_outcome", message: "lost" } };

beforeEach(() => {
  replies.length = 0;
  keys.length = 0;
});

it("keeps the request key until the outcome is known", async () => {
  replies.push(lost, new Error("closed"), { ok: true, value: {} }, { ok: true, value: {} });
  for (let i = 0; i < 4; i += 1) await send("same edit");
  expect(keys[0]).toBeTruthy();
  expect(keys.slice(0, 3)).toEqual([keys[0], keys[0], keys[0]]);
  expect(keys[3], "a finished edit starts a new request").not.toBe(keys[0]);
});

it("gives another edit, and a refused one, its own key", async () => {
  replies.push(lost, { ok: false, error: { reason: "thread_running", message: "busy" } }, { ok: true, value: {} });
  await send("first");
  await send("second");
  await send("second");
  expect(new Set(keys).size).toBe(3);
});

it("never forgets an unsettled edit, however many follow", async () => {
  replies.push(...Array.from({ length: 102 }, () => lost));
  await send("oldest");
  for (let i = 0; i < 100; i += 1) await send("edit " + i);
  await send("oldest");
  expect(keys[101]).toBe(keys[0]);
});

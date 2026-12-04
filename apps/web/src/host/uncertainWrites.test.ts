import { describe, expect, it } from "vitest";
import { commandKeepingUncertainKey } from "./uncertainWrites.ts";

type Body = { readonly type: string; readonly threadId: string; readonly [k: string]: unknown };

/** A client whose answers are scripted per call: "unknown" (the host may have applied it), "ok" or "refused". */
function scripted(answers: readonly ("unknown" | "ok" | "refused")[]) {
  const sent: { body: Body; key: string }[] = [];
  let i = 0;
  const client = {
    command: async (body: Body, key: string) => {
      sent.push({ body, key });
      const a = answers[i++] ?? "ok";
      return a === "ok" ? { ok: true } : { ok: false, error: { code: a === "unknown" ? "unknown_outcome" : "failed_precondition", message: a } };
    },
  };
  return { client: client as never, sent };
}

describe("commandKeepingUncertainKey", () => {
  it("retries each write whose answer was lost with its own key, whatever other writes did meanwhile", async () => {
    const { client, sent } = scripted(["unknown", "unknown", "ok", "ok", "ok"]);
    const mode = { type: "change_thread", threadId: "t", runtimeMode: "approval-required" } as const;
    const promote = { type: "promote_to_steer", threadId: "t", inputId: "i1" } as const;
    await commandKeepingUncertainKey(client, mode);
    await commandKeepingUncertainKey(client, promote);
    await commandKeepingUncertainKey(client, { type: "resume_queue", threadId: "t" } as const);
    await commandKeepingUncertainKey(client, promote);
    await commandKeepingUncertainKey(client, mode);
    expect(sent[3]!.key).toBe(sent[1]!.key);
    expect(sent[4]!.key).toBe(sent[0]!.key);
    expect(new Set(sent.slice(0, 3).map((s) => s.key)).size).toBe(3);
  });

  it("uses a fresh key once a write was answered, applied or refused", async () => {
    const { client, sent } = scripted(["unknown", "ok", "refused", "ok"]);
    const pin = { type: "pin_thread", threadId: "t" } as const;
    await commandKeepingUncertainKey(client, pin);
    await commandKeepingUncertainKey(client, pin);
    await commandKeepingUncertainKey(client, pin);
    await commandKeepingUncertainKey(client, pin);
    expect(sent[1]!.key).toBe(sent[0]!.key);
    expect(sent[2]!.key).not.toBe(sent[1]!.key);
    expect(sent[3]!.key).not.toBe(sent[2]!.key);
  });
});

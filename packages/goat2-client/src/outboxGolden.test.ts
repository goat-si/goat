// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/outbox-delivery.json runs
// here through outbox.ts and in Rust through crates/goat2-client-core/tests/outbox_delivery_golden.rs.
import type { ClientFrame } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { Outbox, memoryStorage } from "./outbox.ts";
import { replaySharedGolden } from "./testing/sharedGolden.test-utils.ts";

type Step =
  | { readonly op: "add"; readonly id: string; readonly threadId: string }
  | { readonly op: "flush" }
  | { readonly op: "disconnect" }
  | { readonly op: "restart" }
  | { readonly op: "accepted"; readonly id: string }
  | { readonly op: "delivered"; readonly id: string }
  | { readonly op: "resend"; readonly id: string }
  | { readonly op: "discard"; readonly id: string }
  | { readonly op: "refused"; readonly id: string; readonly message: string };

function replaySteps(input: { readonly steps: readonly Step[] }): unknown {
  const storage = memoryStorage();
  // The outbox asks for an entry's id when it is added and for a request id at each send.
  const ids: string[] = [];
  let requests = 0;
  const open = () => new Outbox(storage, () => ids.shift() ?? "req-" + ++requests, () => "2026-12-23T00:00:00.000Z");
  const requestOf = new Map<string, string>();
  const threadOf = (target: { readonly threadId?: string }) => target.threadId ?? null;
  let outbox = open();
  return input.steps.map((step) => {
    const sent: string[] = [];
    const send = (frame: ClientFrame) => {
      if (frame.type !== "send_input") return;
      requestOf.set(frame.clientRequestId, frame.reqId);
      sent.push(frame.clientRequestId);
    };
    if (step.op === "add") {
      ids.push(step.id);
      outbox.add({ threadId: step.threadId }, step.id, "followup");
    } else if (step.op === "flush") outbox.flush(threadOf, send);
    else if (step.op === "disconnect") outbox.onDisconnect();
    else if (step.op === "restart") outbox = open();
    else if (step.op === "accepted") outbox.onAccepted(new Set([step.id]));
    else if (step.op === "delivered") outbox.onResult({ type: "command_result", reqId: requestOf.get(step.id) ?? "", ok: true } as never);
    else if (step.op === "refused") {
      const error = { code: "invalid", reason: "refused", message: step.message, retryable: true };
      outbox.onResult({ type: "command_result", reqId: requestOf.get(step.id) ?? "", ok: false, error } as never);
    } else if (step.op === "discard") outbox.remove(step.id);
    // Not connected: the entry is queued again, and the next flush sends it, as on the phone.
    else outbox.resend(step.id, false, threadOf, send);
    // A confirmed entry only waits for its log line; the phone's outbox has already let it go.
    const entries = outbox.list().filter((entry) => entry.status !== "confirmed");
    return { sent, entries: entries.map((entry) => [entry.clientRequestId, entry.status]) };
  });
}

const answers = await replaySharedGolden("tests/fixtures/outbox-delivery.json", { steps: replaySteps });

describe("outbox golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});

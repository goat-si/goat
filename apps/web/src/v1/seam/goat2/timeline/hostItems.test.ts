import { describe, expect, it } from "vitest";
// P3-R: the inspector's host read (seam hostItems.ts): a refusal shows a sentence for the person, never the host's note.
import type { HostClient } from "../../../../host/client.ts";
import { fetchTurnItemDetail } from "./hostItems.ts";

const refusing = (reason: string, message: string) =>
  ({ getSnapshot: () => ({ state: { threads: {} } }), command: async () => ({ ok: false, error: { code: "x", reason, message, retryable: false } }) }) as unknown as HostClient;

describe("fetchTurnItemDetail", () => {
  it("maps refusals to the person's sentence and never shows the host's message", async () => {
    const cases: Array<[string, string]> = [
      ["not_available", "Output isn't available any more."],
      ["request_not_found", "Output is no longer available."],
      ["not_connected", "Not connected to this Mac's GOAT."],
      ["no_answer", "Not connected to this Mac's GOAT."],
      ["internal", "Couldn't load this item."],
    ];
    for (const [reason, text] of cases) {
      await expect(fetchTurnItemDetail(refusing(reason, "no session is running /private/x"), "t", "i")).rejects.toThrow(text);
    }
  });

  it("an answer without an item is no item; an undecodable item is a plain failure", async () => {
    const answering = (value: unknown) => ({ getSnapshot: () => ({ state: { threads: {} } }), command: async () => ({ ok: true, value }) }) as unknown as HostClient;
    await expect(fetchTurnItemDetail(answering({}), "t", "i")).resolves.toEqual({ item: null });
    await expect(fetchTurnItemDetail(answering({ turnItem: { type: "nonsense" } }), "t", "i")).rejects.toThrow("This item's detail could not be read.");
  });
});

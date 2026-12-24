import { describe, expect, it, vi } from "vitest";
// P3-R: the inspector's host read (seam hostItems.ts): a refusal shows a sentence for the person, never the host's note.
import type { HostClient } from "../host/client.ts";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import { fetchTurnItemDetail, installHistoryAddresses, MAX_CACHED_TOOL_IMAGE_CHARS, resolveToolOutputImageSource } from "./hostItems.ts";

const refusing = (reason: string, message: string) =>
  ({ getSnapshot: () => ({ state: { threads: {} } }), command: async () => ({ ok: false, error: { code: "x", reason, message, retryable: false } }) }) as unknown as HostClient;

describe("inline tool images", () => {
  it("drops them on a deep reclaim pass, and a pass during a read loses nothing", async () => {
    const at = "2026-12-23T00:00:00.000Z";
    let duringRead = () => {};
    const command = vi.fn(async ({ itemId }: { itemId: string }) => {
      duringRead();
      return { ok: true, value: { turnItem: {
        id: itemId, type: "dynamic_tool", threadId: "t", runId: null, nodeId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null,
        parentItemId: null, ordinal: 0, status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at,
        toolName: "shot", input: {}, output: { content: [{ type: "image", mimeType: "image/png", data: "AAAA" }] },
      } } };
    });
    const client = { getSnapshot: () => ({ state: { threads: {} } }), command } as unknown as HostClient;
    const show = () => resolveToolOutputImageSource(client, "t", "i", 0);
    await show();
    noteIdleReclaimCandidate("thread-switch");
    await show();
    expect(command).toHaveBeenCalledTimes(1);
    duringRead = () => noteIdleReclaimCandidate("memory-watchdog");
    noteIdleReclaimCandidate("window-hidden");
    expect(await show()).toMatchObject({ kind: "data-url" });
    expect(command).toHaveBeenCalledTimes(2);
  });

  it("keeps recent images within a total size and reads an older one from the host again", async () => {
    const data = "A".repeat(MAX_CACHED_TOOL_IMAGE_CHARS / 4);
    const at = "2026-12-23T00:00:00.000Z";
    const command = vi.fn(async ({ itemId }: { itemId: string }) => ({ ok: true, value: { turnItem: {
      id: itemId, type: "dynamic_tool", threadId: "t", runId: null, nodeId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null,
      parentItemId: null, ordinal: 0, status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at,
      toolName: "shot", input: {}, output: { content: [{ type: "image", mimeType: "image/png", data }] },
    } } }));
    const client = { getSnapshot: () => ({ state: { threads: {} } }), command } as unknown as HostClient;
    const show = (id: string) => resolveToolOutputImageSource(client, "t", id, 0);
    for (let n = 0; n < 8; n++) expect(await show("i" + n)).toMatchObject({ kind: "data-url" });
    expect(command).toHaveBeenCalledTimes(8);
    await show("i7");
    expect(command).toHaveBeenCalledTimes(8);
    await show("i0");
    expect(command).toHaveBeenCalledTimes(9);
  });
});

describe("fetchTurnItemDetail", () => {
  it("reads an inherited item's original host address", async () => {
    const command = vi.fn().mockResolvedValue({ ok: true, value: {} });
    const client = { getSnapshot: () => ({ state: { threads: {} } }), command } as unknown as HostClient;
    const dispose = installHistoryAddresses(client, "child", new Map([["qualified", { sourceThreadId: "parent", originalItemId: "same", originalRunId: "run" }]]));
    await fetchTurnItemDetail(client, "parent", "qualified");
    expect(command).toHaveBeenCalledWith({ type: "get_turn_item", threadId: "parent", itemId: "same", runId: "run" });
    dispose();
  });

  it("keeps addresses installed by another view of the same fork", async () => {
    const command = vi.fn().mockResolvedValue({ ok: true, value: {} });
    const client = { getSnapshot: () => ({ state: { threads: {} } }), command } as unknown as HostClient;
    const addresses = new Map([["qualified", { sourceThreadId: "parent", originalItemId: "same", originalRunId: "run" }]]);
    const disposeFirst = installHistoryAddresses(client, "child", addresses);
    const disposeSecond = installHistoryAddresses(client, "child", addresses);
    disposeSecond();
    await fetchTurnItemDetail(client, "parent", "qualified");
    expect(command).toHaveBeenCalledWith({ type: "get_turn_item", threadId: "parent", itemId: "same", runId: "run" });
    disposeFirst();
  });
  it("maps refusals to the person's sentence and never shows the host's message", async () => {
    const cases: Array<[string, string]> = [
      ["not_available", "This run's output wasn't kept."],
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

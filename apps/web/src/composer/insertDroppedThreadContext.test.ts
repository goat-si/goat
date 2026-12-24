// Threads dropped on a composer: its own thread is left out, by id and machine together.
import { describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { insertDroppedThreadContext } from "./insertDroppedThreadContext.ts";

const machine = { nodeId: "node-2", name: "Studio" };
const client = { getSnapshot: () => ({ state: { cards: {} } }) } as unknown as Pick<HostClient, "getSnapshot">;

function drop(self: Parameters<typeof insertDroppedThreadContext>[1], ref: { readonly threadId: string; readonly environmentId?: string }) {
  const insertChips = vi.fn();
  insertDroppedThreadContext(client, self, { current: { insertChips } } as unknown as Parameters<typeof insertDroppedThreadContext>[2], [ref]);
  return insertChips.mock.calls.length === 1;
}

describe("insertDroppedThreadContext", () => {
  it("leaves out the composer's own thread, here and on another machine", () => {
    expect(drop({ id: "t" }, { threadId: "t" })).toBe(false);
    expect(drop({ id: "t" }, { threadId: "t", environmentId: "goat2-local" })).toBe(false);
    expect(drop({ id: "t", machine }, { threadId: "t", environmentId: "node-2" })).toBe(false);
  });
  it("takes another thread, also one with the same id on another machine", () => {
    expect(drop({ id: "t" }, { threadId: "u" })).toBe(true);
    expect(drop({ id: "t" }, { threadId: "t", environmentId: "node-2" })).toBe(true);
    expect(drop({ id: "t", machine }, { threadId: "t" })).toBe(true);
    expect(drop(null, { threadId: "t" })).toBe(true);
  });
});

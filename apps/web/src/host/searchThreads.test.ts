import { describe, expect, it } from "vitest";
import { client_frame__search_threads, host_frame__command_result_search_threads } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { FakeHost } from "./fakeHost.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld } from "./demoWorld.ts";
import { resolveHostThreadSearcher } from "../v1/seam/goat2/palette/search.ts";

const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const setup = async () => {
  const world = demoWorld();
  const fake = new FakeHost(world, { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  await tick(5);
  const title = Object.values(world.threads)[0]!.card.title;
  return { fake, client, title };
};

describe("HostClient.searchThreads (search_threads, P5-S)", () => {
  it("sends one search_threads frame and returns the host's ThreadSearchResults", async () => {
    const { client, fake, title } = await setup();
    const word = title.split(/\s+/).find((w) => w.length >= 3)!;
    const answer = await client.searchThreads({ query: word, limit: 5 });
    const sent = fake.received.filter((f) => (f as { type?: string }).type === "search_threads");
    expect(sent).toEqual([expect.objectContaining({ type: "search_threads", query: word, limit: 5, reqId: expect.any(String), clientRequestId: expect.any(String) })]);
    expect(answer.ok).toBe(true);
    expect(answer.ok && answer.value.matches.some((m) => m.title === title)).toBe(true);
    expect(await client.searchThreads({ query: "x" })).toMatchObject({ ok: false, error: { code: "invalid_request" } });
  });
  it("is what the palette's host searcher finds and reads", async () => {
    const { client, title } = await setup();
    const searcher = resolveHostThreadSearcher(client);
    expect(searcher).not.toBeNull();
    const word = title.split(/\s+/).find((w) => w.length >= 3)!;
    const found = await searcher!({ query: word, limit: 5 });
    expect(found.matches.some((m) => m.title === title)).toBe(true);
    expect(found.indexComplete).toBe(true);
  });
  it("reserves its request id: an identical repeat searches again, other arguments conflict", async () => {
    const { client, title } = await setup();
    const word = title.split(/\s+/).find((w) => w.length >= 3)!;
    const first = await client.command({ type: "search_threads", query: word }, "same-key");
    const again = await client.command({ type: "search_threads", query: word }, "same-key");
    expect(first.ok && again.ok).toBe(true);
    expect(again.ok && again.value?.deduped).toBeUndefined();
    const other = await client.command({ type: "search_threads", query: "something else" }, "same-key");
    expect(other).toMatchObject({ ok: false, error: { reason: "idempotency_conflict" } });
  });
  it("sends only the frame's own fields", async () => {
    const { client, fake } = await setup();
    await client.searchThreads({ query: "plover", limit: 3, projectId: "p1" } as unknown as Parameters<HostClient["searchThreads"]>[0]);
    const sent = fake.received.filter((f) => (f as { type?: string }).type === "search_threads");
    expect(sent).toHaveLength(1);
    expect(Object.keys(sent[0]!).sort()).toEqual(["clientRequestId", "limit", "query", "reqId", "type"]);
  });
  it("matches the contract fixtures", () => {
    expect(client_frame__search_threads.type).toBe("search_threads");
    expect(host_frame__command_result_search_threads.value.searchThreads.matches[0]!.runId).toBe("run-1");
  });
});

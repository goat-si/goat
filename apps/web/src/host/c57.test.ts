import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";

it("records a regeneration before producing a matching auto title", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-11-30T00:00:00Z" });
  await new Promise((resolve) => setTimeout(resolve, 5));
  host.send({ type: "regenerate_thread_title", reqId: "r", clientRequestId: "c", threadId: "t-main" } as never);
  await new Promise((resolve) => setTimeout(resolve, 0));
  const thread = host.world.threads["t-main"]!;
  const events = thread.lines.filter((line) => line.type === "thread.changed");
  expect(events).toEqual(expect.arrayContaining([expect.objectContaining({ titleRegeneration: expect.objectContaining({ requestId: "c" }) })]));
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(thread.card).toMatchObject({ titleSource: "auto", lastTitleRegeneration: { requestId: "c", outcome: "renamed" } });
  expect(thread.card.titleRegeneration).toBeUndefined();
});

import { expect, it, vi } from "vitest";
import { setup } from "../client.test-utils.ts";

it("moves the source card once, refuses cycles and records an explicit top-level edge", async () => {
  const { fake, client } = setup();
  try {
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const source = fake.world.threads["t-auth"]!;
    const target = fake.world.threads["t-billing"]!;
    const before = source.lines.length;
    const move = (threadId: string, parentThreadId: string | null) =>
      client.command({ type: "set_thread_parent", threadId, parentThreadId });
    expect((await move(source.card.id, null)).ok).toBe(true);
    expect(source.lines).toHaveLength(before);
    expect((await move(source.card.id, target.card.id)).ok).toBe(true);
    expect(source.card.organizedParentThreadId).toBe(target.card.id);
    expect((await move(source.card.id, target.card.id)).ok).toBe(true);
    expect(source.lines).toHaveLength(before + 1);
    expect((await move(target.card.id, source.card.id)).ok).toBe(false);
    expect((await move(source.card.id, "absent")).ok).toBe(false);
    expect((await move(source.card.id, null)).ok).toBe(true);
    expect(source.card.organizedParentThreadId).toBeNull();
    expect(source.lines.at(-1)).toMatchObject({ type: "thread.changed", organizedParentThreadId: null });
  } finally {
    client.close();
  }
});

it("detaches a launched thread from its launcher once", async () => {
  const { fake, client } = setup();
  try {
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const thread = fake.world.threads["t-auth"]!;
    thread.card = { ...thread.card, launchedBy: { kind: "launch", threadId: "t-billing", environmentId: null, via: "thread_launch" } as never, organizedParentThreadId: "t-billing" };
    const detach = () => client.command({ type: "set_thread_parent", threadId: thread.card.id, parentThreadId: null, detach: true });
    expect((await detach()).ok).toBe(true);
    expect(thread.card.launchedBy).toBeUndefined();
    expect(thread.card.organizedParentThreadId).toBeUndefined();
    expect(thread.lines.at(-1)).toMatchObject({ type: "thread.changed", launchedBy: null });
    expect((await detach()).ok).toBe(false);
  } finally {
    client.close();
  }
});

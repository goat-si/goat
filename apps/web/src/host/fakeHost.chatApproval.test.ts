// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import type { LogLine } from "./wire.ts";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { memoryStorage } from "./outbox.ts";

const hosts: FakeHost[] = [];
afterEach(() => {
  for (const host of hosts.splice(0)) host.close();
});

function opened(requestId: string): LogLine {
  return {
    seq: 10_000,
    at: "2026-12-18T10:00:00.000Z",
    type: "request.opened",
    requestId,
    runId: null,
    itemId: null,
    kind: "approval",
    summary: "Run the tests?",
    openedAt: "2026-12-18T10:00:00.000Z",
  } as LogLine;
}

async function setup() {
  const fake = new FakeHost(demoWorld(), { startDelayMs: 0 });
  hosts.push(fake);
  const thread = fake.world.threads["t-copy"];
  if (!thread) throw new Error("missing demo thread");
  thread.lines.push(opened("request-chat-1"));
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
  return { fake, client };
}

it("resolves the one open approval through send_chat_approval", async () => {
  const { fake, client } = await setup();
  const result = await client.command({
    type: "send_chat_approval",
    threadId: "t-copy",
    text: "승인",
    chatApprovalBinding: {
      requestId: "request-chat-1",
      approvalContentHash: "sha256:fake",
      cardRevision: Date.parse("2026-12-18T10:00:00.000Z"),
      expiresAtMs: Date.parse("2026-12-18T10:10:00.000Z"),
    },
  });
  expect(result.ok).toBe(true);
  expect(fake.world.threads["t-copy"]?.lines).toContainEqual(
    expect.objectContaining({
      type: "request.resolved",
      requestId: "request-chat-1",
      outcome: "accept",
    }),
  );
  expect(fake.world.threads["t-copy"]?.lines.some((line) => line.type === "input.accepted" && line.text === "승인")).toBe(false);
  client.close();
});

it("refuses to choose between multiple open requests", async () => {
  const { fake, client } = await setup();
  fake.world.threads["t-copy"]?.lines.push(opened("request-chat-2"));
  const result = await client.command({
    type: "send_chat_approval",
    threadId: "t-copy",
    text: "yes",
    chatApprovalBinding: {
      requestId: "request-chat-1",
      approvalContentHash: "sha256:fake",
      cardRevision: Date.parse("2026-12-18T10:00:00.000Z"),
      expiresAtMs: Date.parse("2026-12-18T10:10:00.000Z"),
    },
  });
  // As the real host: a card the word cannot be bound to alone is "card changed", tap it instead.
  expect(result).toMatchObject({ ok: false, error: { reason: "invalid_request" } });
  expect(
    fake.world.threads["t-copy"]?.lines.some(
      (line) =>
        line.type === "request.resolved" &&
        (line.requestId === "request-chat-1" || line.requestId === "request-chat-2"),
    ),
  ).toBe(false);
  client.close();
});

import { expect, it, vi } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

it("deletes a card and replays the result without repeating the removal", async () => {
  const host = new FakeHost(demoWorld());
  const frames: HostFrame[] = [];
  host.onFrame((f) => frames.push(f));
  await new Promise((r) => setTimeout(r, 5));
  host.send({ type: "subscribe_cards", subId: "s", after: null });
  const command: Extract<ClientFrame, { type: "delete_thread" }> = { type: "delete_thread", reqId: "r1", clientRequestId: "key", threadId: "t-main" };
  host.send(command);
  await new Promise((r) => setTimeout(r, 5));
  host.send({ ...command, reqId: "r2" });
  host.send({ ...command, reqId: "r3", threadId: "SECRET_SENTINEL" } as ClientFrame);
  await new Promise((r) => setTimeout(r, 5));
  expect(host.world.threads["t-main"]).toBeUndefined();
  expect(frames.filter((f) => f.type === "card_removed" && f.threadId === "t-main")).toHaveLength(1);
  const results = frames.filter((f) => f.type === "command_result");
  expect(results.find((f) => f.reqId === "r1")?.ok).toBe(true);
  expect(results.find((f) => f.reqId === "r2")?.ok).toBe(true);
  expect(results.find((f) => f.reqId === "r3")?.error?.reason).toBe("idempotency_conflict");
  expect(JSON.stringify(results)).not.toContain("SECRET_SENTINEL");
  host.close();
});

it.each([0, 100])("deletion prevents later card updates with start delay %i", async (startDelayMs) => {
  vi.useFakeTimers();
  const host = new FakeHost(demoWorld(), { startDelayMs, runStepMs: 100 });
  try {
    const frames: HostFrame[] = [];
    host.onFrame((f) => frames.push(f));
    await vi.advanceTimersByTimeAsync(0);
    host.send({ type: "subscribe_cards", subId: "s", after: null });
    host.send({ type: "send_input", reqId: "send", clientRequestId: "send", threadId: "t-copy", text: "hello", mode: "followup" });
    await vi.advanceTimersByTimeAsync(0);
    expect(host.world.threads["t-copy"]?.card.status).toBe(startDelayMs ? "queued" : "running");
    host.send({ type: "delete_thread", reqId: "delete", clientRequestId: "delete", threadId: "t-copy" });
    await vi.advanceTimersByTimeAsync(500);
    const removed = frames.findIndex((f) => f.type === "card_removed" && f.threadId === "t-copy");
    expect(removed).toBeGreaterThanOrEqual(0);
    expect(frames.slice(removed + 1).filter((f) => f.type === "card_changed" && f.card.id === "t-copy")).toEqual([]);
  } finally {
    host.close();
    vi.useRealTimers();
  }
});

it("deletion during a pending title regeneration prevents a later card update", async () => {
  vi.useFakeTimers();
  const host = new FakeHost(demoWorld());
  try {
    const frames: HostFrame[] = [];
    host.onFrame((f) => frames.push(f));
    await vi.advanceTimersByTimeAsync(0);
    host.send({ type: "subscribe_cards", subId: "s", after: null });
    host.send({ type: "regenerate_thread_title", reqId: "regen", clientRequestId: "regen", threadId: "t-copy" });
    host.send({ type: "delete_thread", reqId: "delete", clientRequestId: "delete", threadId: "t-copy" });
    await vi.advanceTimersByTimeAsync(500);
    const removed = frames.findIndex((f) => f.type === "card_removed" && f.threadId === "t-copy");
    expect(removed).toBeGreaterThanOrEqual(0);
    expect(frames.slice(removed + 1).filter((f) => f.type === "card_changed" && f.card.id === "t-copy")).toEqual([]);
  } finally {
    host.close();
    vi.useRealTimers();
  }
});

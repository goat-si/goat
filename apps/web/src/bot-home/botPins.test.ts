import { describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { BotRowData } from "../host/store.ts";
import { movePinsToHost, pinBot, unpinBot } from "./botPins.ts";

const row = (botId: string, card: Partial<ThreadCard> = {}, extra: Partial<BotRowData> = {}): BotRowData => ({
  botId, threadId: "t-" + botId, name: botId, purpose: "", face: null, role: "member", state: "idle", line: "", updatedAt: null, card: { id: "t-" + botId, ...card } as ThreadCard, ...extra,
});
const pinned = (key: string) => ({ pinnedAt: "2026-12-01T00:00:00Z", pinOrderKey: key });
function host(answer: (command: { type: string; threadId: string }) => boolean = () => true) {
  const command = vi.fn(async (sent: { type: string; threadId: string }) => ({ ok: answer(sent) }));
  return { client: { command } as unknown as HostClient, sent: () => command.mock.calls.map(([sent]) => sent) };
}

describe("bot pins on the host", () => {
  it("pins at the end, and moves a pinned bot without pinning it again", async () => {
    const rows = [row("a", pinned("g")), row("b", pinned("p")), row("c")];
    const end = host();
    expect(await pinBot(end.client, rows, "c")).toBe(true);
    expect(end.sent()).toEqual([expect.objectContaining({ type: "pin_thread", threadId: "t-c" })]);
    const front = host();
    expect(await pinBot(front.client, rows, "b", 0)).toBe(true);
    expect(front.sent()).toEqual([expect.objectContaining({ type: "reorder_pinned_thread", threadId: "t-b" })]);
    expect((front.sent()[0] as unknown as { orderKey: string }).orderKey < "g").toBe(true);
  });
  it("sends a remote bot's pin to its own computer and reports a refusal", async () => {
    const machine = { nodeId: "n1", name: "Studio" };
    const away = [row("a", { machine } as Partial<ThreadCard>)];
    const ok = host();
    await pinBot(ok.client, away, "a");
    expect(ok.sent()[0]).toMatchObject({ machine });
    const refused = host(() => false);
    expect(await pinBot(refused.client, away, "a")).toBe(false);
    expect(await unpinBot(refused.client, away, "a")).toBe(false);
  });
  it("does nothing for the main bot, which always leads", async () => {
    const h = host();
    expect(await pinBot(h.client, [row("main", {}, { role: "main" })], "main")).toBe(false);
    expect(h.sent()).toEqual([]);
  });
  it("moves this window's old pins once, in order, and keeps those the host refused or does not list", async () => {
    const rows = [row("main", {}, { role: "main" }), row("done", pinned("g")), row("x"), row("y"), row("late", {}, { card: null })];
    const h = host((sent) => sent.threadId !== "t-y");
    expect(await movePinsToHost(h.client, rows, ["main", "x", "gone", "done", "y", "late"])).toEqual(["gone", "y", "late"]);
    expect(h.sent().map((sent) => sent.threadId)).toEqual(["t-x", "t-y"]);
    expect((h.sent()[0] as unknown as { orderKey: string }).orderKey > "g").toBe(true);
  });
});

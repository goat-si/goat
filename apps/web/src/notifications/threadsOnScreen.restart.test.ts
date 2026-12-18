// threadsOnScreen during a restarted host's roster answer (owner 2026-12-18): it waits for the selected bot as the
// workspace's usePoolSelection does, so presence and notifications never count main's chat as open in between.
import { describe, expect, it } from "vitest";
import type { BotProfile, ThreadCard } from "@goat2/contracts-rs";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { threadsOnScreen } from "./ThreadNotifications.tsx";

const card = (id: string, botId: string) => ({ id, kind: "bot", botId, title: id, archivedAt: null, updatedAt: "2026-12-18T00:00:00Z" }) as unknown as ThreadCard;

describe("threadsOnScreen while the local roster arrives", () => {
  it("waits for the selected bot until the roster answer is complete, then falls back to main as before", () => {
    const main = { botId: "main", name: "Atlas", role: "main", sessionThreadId: "t-main" } as BotProfile;
    const ui = { ...DEFAULT_UI, mode: "bots" as const, botId: "reviewer" };
    const cards = { "t-main": card("t-main", "main"), "t-reviewer": card("t-reviewer", "reviewer") };
    expect(threadsOnScreen(ui, { cards, bots: { main }, cardsCaughtUp: false })).toEqual([]);
    expect(threadsOnScreen(ui, { cards: { "t-main": cards["t-main"] }, bots: { main }, cardsCaughtUp: true })).toEqual(["t-main"]);
  });
});

import { describe, expect, it } from "vitest";
import type { BotRowData } from "../host/store.ts";
import { botNavigationIds, stepBotId } from "./botNavigation.ts";

const row = (botId: string, role: "main" | "member" = "member", updatedAt: string | null = null): BotRowData => ({
  botId, threadId: `t-${botId}`, name: botId, purpose: "", face: null, role, state: "idle", line: "", updatedAt, card: null,
});

describe("bot navigation (#4246 bot.previous / bot.next / bot.jump.N)", () => {
  const rows = [row("ci", "member", "2026-12-23T09:00:00Z"), row("main", "main"), row("scout", "member", "2026-12-24T09:00:00Z"), row("docs", "member", "2026-12-16T09:00:00Z")];

  it("follows the sidebar: pinned bots first, then the roster (main, then newest first)", () => {
    expect(botNavigationIds(rows, ["docs"])).toEqual(["docs", "main", "scout", "ci"]);
  });

  it("steps with wrap and starts at the first bot from outside the bots view", () => {
    const ids = botNavigationIds(rows, []);
    expect(ids).toEqual(["main", "scout", "ci", "docs"]);
    expect(stepBotId(ids, "main", -1)).toBe("docs");
    expect(stepBotId(ids, "docs", 1)).toBe("main");
    expect(stepBotId(ids, "scout", 1)).toBe("ci");
    expect(stepBotId(ids, null, 1)).toBe("main");
    expect(stepBotId([], "main", 1)).toBeNull();
  });
});

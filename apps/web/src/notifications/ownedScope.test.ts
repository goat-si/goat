import { describe, expect, it } from "vitest";
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import { ownedNotificationLineage } from "./coordinator.ts";

const card = (id: string, extra: Partial<ThreadCard> = {}) => ({ id, kind: "thread", botId: null, parent: null, ...extra }) as ThreadCard;
const bot = (extra: Partial<BotProfile> = {}) => ({ botId: "bot", sessionThreadId: "root", trustOrigin: "local_owner", ...extra }) as BotProfile;

describe("owned notification lineage", () => {
  it("admits personal and active owned bot descendants", () => {
    const cards = { root: card("root", { kind: "bot", botId: "bot" as ThreadCard["botId"] }), child: card("child", { parent: { threadId: "root" } as ThreadCard["parent"] }) };
    expect(ownedNotificationLineage("child", cards, { bot: bot() })).toBe(true);
    const { trustOrigin: _defaultOrigin, ...legacyBot } = bot();
    void _defaultOrigin;
    expect(ownedNotificationLineage("child", cards, { bot: legacyBot })).toBe(true);
    expect(ownedNotificationLineage("root", { root: card("root") }, {})).toBe(true);
  });
  it("fails closed for unowned, archived, missing and remote lineage", () => {
    const root = card("root", { kind: "bot", botId: "bot" as ThreadCard["botId"] });
    const child = card("child", { forkedFrom: { threadId: "root" } as NonNullable<ThreadCard["forkedFrom"]> });
    expect(ownedNotificationLineage("child", { child }, {})).toBe(false);
    expect(ownedNotificationLineage("child", { child: card("child", { sideChatOf: "" }) }, {})).toBe(false);
    expect(ownedNotificationLineage("child", { child, root }, { bot: bot({ trustOrigin: "organization" }) })).toBe(false);
    expect(ownedNotificationLineage("child", { child, root }, { bot: bot({ archivedAt: "now" }) })).toBe(false);
    expect(ownedNotificationLineage("child", { child, root }, { bot: bot({ archivedAt: "" }) })).toBe(false);
    expect(ownedNotificationLineage("child", { child: card("child", { launchedBy: { environmentId: "remote" } as NonNullable<ThreadCard["launchedBy"]> }) }, {})).toBe(false);
    expect(ownedNotificationLineage("child", { child: card("child", { launchedBy: { environmentId: "" } as NonNullable<ThreadCard["launchedBy"]> }) }, {})).toBe(false);
    expect(ownedNotificationLineage("child", { child: card("child", { launchedBy: {} as NonNullable<ThreadCard["launchedBy"]> }) }, {})).toBe(false);
    expect(ownedNotificationLineage("thr_slack_x", { thr_slack_x: card("thr_slack_x") }, {})).toBe(false);
  });
});

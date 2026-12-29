import { describe, expect, it } from "vitest";
import type { BotProfile, ThreadCard } from "@goat2/contracts-rs";
import { ownedAlertLineage } from "./agentAlertScope.ts";

const card = (id: string, extra: Partial<ThreadCard> = {}) => ({ id, kind: "thread", botId: null, parent: null, ...extra }) as ThreadCard;
const bot = (extra: Partial<BotProfile> = {}) => ({ botId: "bot", sessionThreadId: "root", trustOrigin: "local_owner", ...extra }) as BotProfile;

describe("owned alert lineage", () => {
  it("admits personal and active owned bot descendants", () => {
    const cards = { root: card("root", { kind: "bot", botId: "bot" as ThreadCard["botId"] }), child: card("child", { parent: { threadId: "root" } as ThreadCard["parent"] }) };
    expect(ownedAlertLineage("child", cards, { bot: bot() })).toBe(true);
    const { trustOrigin: _defaultOrigin, ...legacyBot } = bot();
    void _defaultOrigin;
    expect(ownedAlertLineage("child", cards, { bot: legacyBot })).toBe(true);
    expect(ownedAlertLineage("root", { root: card("root") }, {})).toBe(true);
  });
  it("fails closed for unowned, archived, missing and remote lineage", () => {
    const root = card("root", { kind: "bot", botId: "bot" as ThreadCard["botId"] });
    const child = card("child", { forkedFrom: { threadId: "root" } as NonNullable<ThreadCard["forkedFrom"]> });
    expect(ownedAlertLineage("child", { child }, {})).toBe(false);
    expect(ownedAlertLineage("child", { child: card("child", { sideChatOf: "" }) }, {})).toBe(false);
    expect(ownedAlertLineage("child", { child, root }, { bot: bot({ trustOrigin: "organization" }) })).toBe(false);
    expect(ownedAlertLineage("child", { child, root }, { bot: bot({ archivedAt: "now" }) })).toBe(false);
    expect(ownedAlertLineage("child", { child, root }, { bot: bot({ archivedAt: "" }) })).toBe(false);
    expect(ownedAlertLineage("child", { child: card("child", { launchedBy: { environmentId: "remote" } as NonNullable<ThreadCard["launchedBy"]> }) }, {})).toBe(false);
    expect(ownedAlertLineage("child", { child: card("child", { launchedBy: { environmentId: "" } as NonNullable<ThreadCard["launchedBy"]> }) }, {})).toBe(false);
    expect(ownedAlertLineage("child", { child: card("child", { launchedBy: {} as NonNullable<ThreadCard["launchedBy"]> }) }, {})).toBe(false);
    expect(ownedAlertLineage("thr_slack_x", { thr_slack_x: card("thr_slack_x") }, {})).toBe(false);
    expect(ownedAlertLineage("thr_sidecar_x", { thr_sidecar_x: card("thr_sidecar_x") }, {})).toBe(false);
    expect(ownedAlertLineage("m", { m: card("m", { machine: { nodeId: "n", name: "Studio" } }) }, {})).toBe(false);
  });
});

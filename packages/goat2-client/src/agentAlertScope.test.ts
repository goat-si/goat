import { describe, expect, it } from "vitest";
import type { BotProfile, HostNotificationSettings, ThreadCard } from "@goat2/contracts-rs";
import { agentAlertScopeOf, isAgentAlertScope, ownedAlertLineage, withAgentAlertScope } from "./agentAlertScope.ts";
import { DEFAULT_HOST_NOTIFICATION_SETTINGS } from "./quietHours.ts";

const card = (id: string, extra: Partial<ThreadCard> = {}) => ({ id, kind: "thread", botId: null, parent: null, ...extra }) as ThreadCard;
const bot = (extra: Partial<BotProfile> = {}) => ({ botId: "bot", sessionThreadId: "root", trustOrigin: "local_owner", ...extra }) as BotProfile;

describe("agent alert scope", () => {
  it("reads the host's field, and anything absent or unknown as every agent", () => {
    expect(agentAlertScopeOf({ agentScope: "owned_agents_only" })).toBe("owned_only");
    expect(agentAlertScopeOf({ agentScope: "all_agents" })).toBe("all");
    expect(agentAlertScopeOf({})).toBe("all");
    expect(agentAlertScopeOf(null)).toBe("all");
    expect(agentAlertScopeOf(undefined)).toBe("all");
    expect(agentAlertScopeOf({ agentScope: "team_agents" } as unknown as HostNotificationSettings)).toBe("all");
  });

  it("writes the same field iOS, Android and the host use, and keeps every other setting", () => {
    const quietHours = { enabled: true, start: "22:00", end: "08:00" };
    const before: HostNotificationSettings = { ...DEFAULT_HOST_NOTIFICATION_SETTINGS, quietHours, hidePreviews: true };
    const after = withAgentAlertScope(before, "owned_only");
    expect(after).toEqual({ ...before, agentScope: "owned_agents_only" });
    expect(withAgentAlertScope(after, "all")).toEqual({ ...before, agentScope: "all_agents" });
    expect(before.agentScope).toBeUndefined();
  });

  it("tells its own values from others", () => {
    expect(["all", "owned_only"].every(isAgentAlertScope)).toBe(true);
    expect(["all_agents", "", null, 1].some(isAgentAlertScope)).toBe(false);
  });
});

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

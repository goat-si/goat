import { describe, expect, it } from "vitest";
import {
  DEFAULT_SLACK_APP_NAME,
  SLACK_AGENT_DESCRIPTION,
  SLACK_CREATE_APP_BASE_URL,
  buildSlackAppManifest,
  checkSlackTokenField,
  classifySlackToken,
  normalizeSlackAppName,
  redactSlackSecrets,
  slackLinkCommand,
  slackManifestBundle,
  slackToolOptInScopes,
  swapSlackTokens,
} from "./slackManifest.ts";

// Built from parts so no token-shaped literal sits in the source.
const tok = (prefix: string) => [prefix, "1111", "2222", "abcdef"].join("-");

describe("Slack app manifest", () => {
  it("recommended preset: Agent View, Socket Mode, full scopes and events, never assistant_view", () => {
    const manifest = buildSlackAppManifest("recommended");
    expect(manifest.display_information.name).toBe("GOAT 2");
    expect(manifest.features.bot_user.display_name).toBe("GOAT 2");
    expect(manifest.features.app_home).toEqual({ messages_tab_enabled: true, messages_tab_read_only_enabled: false });
    expect(manifest.features.agent_view).toEqual({ agent_description: "Work with your local GOAT agent from Slack." });
    expect("assistant_view" in manifest.features).toBe(false);
    expect(manifest.oauth_config.scopes.bot).toEqual([
      "chat:write", "assistant:write", "im:history", "app_mentions:read", "channels:history", "groups:history",
      "channels:read", "groups:read", "reactions:write", "files:read", "files:write", "chat:write.customize",
      "users:read", "users:read.email", "team:read", "im:read", "im:write", "mpim:read", "mpim:history",
      "chat:write.public", "channels:join",
    ]);
    expect(manifest.settings.socket_mode_enabled).toBe(true);
    expect(manifest.settings.interactivity.is_enabled).toBe(true);
    expect(manifest.settings.event_subscriptions.bot_events).toEqual([
      "app_home_opened", "message.im", "app_mention", "app_context_changed", "agent_session_stopped",
      "agent_session_title_changed", "message.channels", "message.groups",
    ]);
  });

  it("minimal preset keeps Agent View and Socket Mode with DM and mention scopes only", () => {
    const manifest = buildSlackAppManifest("minimal");
    expect(manifest.features.agent_view.agent_description).toBe(SLACK_AGENT_DESCRIPTION);
    expect(manifest.oauth_config.scopes.bot).toEqual(["chat:write", "assistant:write", "im:history", "app_mentions:read"]);
    expect(manifest.settings.event_subscriptions.bot_events).toEqual([
      "app_home_opened", "message.im", "app_mention", "app_context_changed", "agent_session_stopped", "agent_session_title_changed",
    ]);
    expect(manifest.settings.socket_mode_enabled).toBe(true);
    expect(manifest.settings.interactivity.is_enabled).toBe(true);
  });

  it("names the app, trimming and capping at Slack's 35 characters, default when blank", () => {
    expect(normalizeSlackAppName("  ")).toBe(DEFAULT_SLACK_APP_NAME);
    expect(normalizeSlackAppName(undefined)).toBe(DEFAULT_SLACK_APP_NAME);
    expect(normalizeSlackAppName("  Ops   Agent ")).toBe("Ops Agent");
    expect(normalizeSlackAppName("x".repeat(50))).toHaveLength(35);
    const manifest = buildSlackAppManifest("recommended", "Team: GOAT #1");
    expect(manifest.display_information.name).toBe("Team: GOAT #1");
    expect(manifest.features.bot_user.display_name).toBe("Team: GOAT #1");
  });

  it("writes YAML with quoted strings and two-space nesting, and JSON that parses to the same manifest", () => {
    const bundle = slackManifestBundle("recommended", "Team: GOAT #1");
    expect(bundle.yaml).toContain('display_information:\n  name: "Team: GOAT #1"\n');
    expect(bundle.yaml).toContain('features:\n  app_home:\n    messages_tab_enabled: true\n    messages_tab_read_only_enabled: false\n');
    expect(bundle.yaml).toContain('  agent_view:\n    agent_description: "Work with your local GOAT agent from Slack."\n');
    expect(bundle.yaml).toContain('oauth_config:\n  scopes:\n    bot:\n      - "chat:write"\n');
    expect(bundle.yaml).toContain('settings:\n  event_subscriptions:\n    bot_events:\n      - "app_home_opened"\n');
    expect(bundle.yaml).toContain("  socket_mode_enabled: true\n");
    expect(bundle.yaml).not.toContain("assistant_view");
    expect(JSON.parse(bundle.json)).toEqual(bundle.manifest);
  });

  it("encodes the YAML exactly once in Slack's create link, newlines and indentation kept, no Base64", () => {
    const bundle = slackManifestBundle("minimal");
    expect(bundle.createUrl.startsWith(SLACK_CREATE_APP_BASE_URL)).toBe(true);
    const encoded = bundle.createUrl.slice(SLACK_CREATE_APP_BASE_URL.length);
    expect(decodeURIComponent(encoded)).toBe(bundle.yaml);
    expect(encoded).toContain("%0A%20%20");
    // Encoded once: no double-encoded percent signs.
    expect(encoded).not.toContain("%25");
    expect(new URL(bundle.createUrl).searchParams.get("manifest_yaml")).toBe(bundle.yaml);
    expect(new URL(bundle.createUrl).searchParams.get("new_app")).toBe("1");
    expect(bundle.urlTooLong).toBe(false);
    expect(bundle.createUrl.length).toBeLessThan(3000);
  });
});

describe("Slack token checks", () => {
  it("classifies tokens by prefix only", () => {
    expect(classifySlackToken(tok("xapp"))).toBe("app");
    expect(classifySlackToken(" " + tok("xoxb"))).toBe("bot");
    expect(classifySlackToken(tok("xoxp"))).toBe("user");
    expect(classifySlackToken(tok("xoxe"))).toBe("other_slack");
    expect(classifySlackToken("hello")).toBe("unknown");
    expect(classifySlackToken("")).toBe("empty");
  });

  it("flags a bot token in the app field (and the reverse) as a swap, and a user token as the wrong kind", () => {
    expect(checkSlackTokenField("appToken", tok("xoxb"))).toEqual({ kind: "swap", belongsIn: "botToken" });
    expect(checkSlackTokenField("botToken", tok("xapp"))).toEqual({ kind: "swap", belongsIn: "appToken" });
    expect(checkSlackTokenField("botToken", tok("xoxp"))).toEqual({ kind: "wrong_kind", found: "user" });
    expect(checkSlackTokenField("appToken", tok("xapp"))).toEqual({ kind: "ok" });
    expect(checkSlackTokenField("appToken", "nope")).toEqual({ kind: "invalid" });
  });

  it("moves a misplaced token to its field, swaps two crossed tokens, and never overwrites a right one", () => {
    const bot = tok("xoxb");
    const app = tok("xapp");
    expect(swapSlackTokens({ appToken: bot, botToken: "" }, "appToken")).toEqual({ appToken: "", botToken: bot });
    expect(swapSlackTokens({ appToken: bot, botToken: app, signingSecret: "s" }, "appToken")).toEqual({
      appToken: app, botToken: bot, signingSecret: "s",
    });
    expect(swapSlackTokens({ appToken: bot, botToken: tok("xoxb") }, "appToken")).toBeNull();
    expect(swapSlackTokens({ appToken: app, botToken: "" }, "appToken")).toBeNull();
  });

  it("adds each Slack tool opt-in's scopes, user scopes only for search, and keeps the link in sync", () => {
    const base = buildSlackAppManifest("recommended");
    expect(base.oauth_config.scopes.user).toBeUndefined();
    expect(slackToolOptInScopes({})).toEqual({ bot: [], user: [] });
    const members = buildSlackAppManifest("recommended", null, { members: true });
    expect(members.oauth_config.scopes.bot).toEqual(base.oauth_config.scopes.bot);
    expect(new Set(members.oauth_config.scopes.bot).size).toBe(members.oauth_config.scopes.bot.length);
    expect(buildSlackAppManifest("minimal", null, { members: true }).oauth_config.scopes.bot).toEqual([
      ...buildSlackAppManifest("minimal").oauth_config.scopes.bot, "users:read", "users:read.email",
    ]);
    // The recommended preset already reads channel history; the minimal one gains it with the opt-in.
    expect(buildSlackAppManifest("recommended", null, { history: true }).oauth_config.scopes.bot).toEqual(base.oauth_config.scopes.bot);
    expect(buildSlackAppManifest("minimal", null, { history: true }).oauth_config.scopes.bot).toEqual([
      "chat:write", "assistant:write", "im:history", "app_mentions:read", "channels:history", "groups:history",
    ]);
    const search = slackManifestBundle("recommended", null, { search: true });
    expect(search.manifest.oauth_config.scopes.bot).toEqual(base.oauth_config.scopes.bot);
    expect(search.manifest.oauth_config.scopes.user).toEqual(["search:read"]);
    expect(search.yaml).toContain('    user:\n      - "search:read"');
    expect(decodeURIComponent(search.createUrl.slice(SLACK_CREATE_APP_BASE_URL.length))).toBe(search.yaml);
    expect(slackManifestBundle("recommended").yaml).not.toContain("search:read");
  });

  it("builds the DM link command", () => {
    expect(slackLinkCommand(" AB12CD ")).toBe("link AB12CD");
  });

  it("redacts token- and signing-secret-shaped text", () => {
    expect(redactSlackSecrets("rejected " + tok("xoxb") + " and " + tok("xapp"))).toBe("rejected [redacted] and [redacted]");
    expect(redactSlackSecrets("secret " + "0123456789abcdef".repeat(2))).toBe("secret [redacted]");
    expect(redactSlackSecrets("lease_conflict")).toBe("lease_conflict");
  });
});


import assert from "node:assert/strict";
import { describe, test } from "node:test";

import {
  buildSlackAppManifest,
  encodeSlackManifestDeepLink,
  renderSlackManifestYaml,
  SLACK_MANIFEST_RECOMMENDED_BOT_EVENTS,
} from "../src/slack/index.ts";

describe("Slack app manifest", () => {
  test("recommended: agent_view, Messages tab, Socket Mode, interactivity, agent events and scopes", () => {
    const manifest = buildSlackAppManifest({
      appName: "GOAT",
      description: "Coding agents",
      agentDescription: "Runs GOAT agents",
    });
    assert.deepEqual(manifest.features.agent_view, { agent_description: "Runs GOAT agents" });
    assert.equal("assistant_view" in manifest.features, false);
    assert.equal(manifest.features.app_home.messages_tab_enabled, true);
    assert.equal(manifest.features.app_home.messages_tab_read_only_enabled, false);
    assert.equal(manifest.settings.socket_mode_enabled, true);
    assert.equal(manifest.settings.interactivity.is_enabled, true);
    for (const event of ["agent_session_stopped", "app_home_opened", "assistant_thread_started", "app_mention", "message.im"]) {
      assert.ok(manifest.settings.event_subscriptions.bot_events.includes(event), event);
    }
    for (const scope of ["chat:write", "chat:write.customize", "assistant:write", "reactions:write", "channels:read", "groups:read", "files:read"]) {
      assert.ok(manifest.oauth_config.scopes.bot.includes(scope), scope);
    }
  });

  test("minimal: a plain Socket Mode bot without agent_view, still interactive", () => {
    const manifest = buildSlackAppManifest({ appName: "GOAT", profile: "minimal" });
    assert.equal(manifest.features.agent_view, undefined);
    assert.equal(manifest.settings.socket_mode_enabled, true);
    assert.equal(manifest.settings.interactivity.is_enabled, true);
    assert.equal(manifest.settings.event_subscriptions.bot_events.includes("agent_session_stopped"), false);
    assert.ok(manifest.oauth_config.scopes.bot.length < SLACK_MANIFEST_RECOMMENDED_BOT_EVENTS.length + 10);
    assert.equal(manifest.oauth_config.scopes.bot.includes("chat:write"), true);
  });

  test("refuses names Slack would reject", () => {
    assert.throws(() => buildSlackAppManifest({ appName: " " }));
    assert.throws(() => buildSlackAppManifest({ appName: "x".repeat(36) }));
    assert.throws(() => buildSlackAppManifest({ appName: "GOAT", backgroundColor: "red" }));
  });

  test("YAML renders nested maps and lists with quoted strings that cannot inject keys", () => {
    const manifest = buildSlackAppManifest({
      appName: "GOAT",
      description: "evil: true\nsettings: {}",
    });
    const yaml = renderSlackManifestYaml(manifest);
    assert.match(yaml, /^_metadata:\n {2}major_version: 1\n/);
    assert.match(yaml, /\n {2}agent_view:\n {4}agent_description: "/);
    assert.match(yaml, /\n {2}socket_mode_enabled: true\n/);
    assert.match(yaml, /\n {2}interactivity:\n {4}is_enabled: true\n/);
    assert.match(yaml, /\n {4}bot:\n {6}- "app_mentions:read"\n/);
    assert.match(yaml, /description: "evil: true\\nsettings: \{\}"/);
    assert.equal(yaml.split("\n").filter((line) => line.startsWith("settings:")).length, 1);
  });

  test("the deep link opens Slack's create-from-manifest flow and round-trips the JSON", () => {
    const manifest = buildSlackAppManifest({ appName: "GOAT & Co" });
    const link = encodeSlackManifestDeepLink(manifest);
    const url = new URL(link);
    assert.equal(url.origin + url.pathname, "https://api.slack.com/apps");
    assert.equal(url.searchParams.get("new_app"), "1");
    assert.deepEqual(JSON.parse(url.searchParams.get("manifest_json") ?? ""), manifest);
    assert.equal(link.includes(" "), false);
  });
});

import { describe, expect, it } from "vitest";
import { resolveV1Navigation } from "./v1Navigation.ts";

const CTX = {
  bots: [
    { botId: "main", threadId: "t-main" },
    { botId: "reviewer", threadId: "t-rev" },
  ],
  projects: [
    { id: "proj-1", workspaceRoot: "/Users/dev/goat-app" },
    { id: "api-server", workspaceRoot: "/Users/dev/api-server" },
  ],
};

describe("resolveV1Navigation (CommandPalette & v1 router bridge)", () => {
  it("routes bare /settings to live /settings/general instead of PlannedSettingsPage", () => {
    expect(resolveV1Navigation({ pathname: "/settings" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/general",
      settingsSearch: {},
    });
    expect(resolveV1Navigation({ pathname: "/settings/" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/general",
      settingsSearch: {},
    });
  });

  it("routes /settings/notifications, /settings/machines, and legacy /settings/connections to live settings pages", () => {
    expect(resolveV1Navigation({ pathname: "/settings/notifications" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/notifications",
      settingsSearch: {},
    });
    expect(resolveV1Navigation({ pathname: "/settings/machines" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/machines",
      settingsSearch: {},
    });
    expect(resolveV1Navigation({ pathname: "/settings/connections" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/machines",
      settingsSearch: {},
    });
    expect(resolveV1Navigation({ pathname: "/settings/slack" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/channels",
      settingsSearch: { channel: "slack" },
    });
    expect(resolveV1Navigation({ pathname: "/settings/slack/", search: { tab: "policy" } }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/channels",
      settingsSearch: { tab: "policy", channel: "slack" },
    });
  });

  it("routes /projects/<projectKey> to /settings/projects before thread matching", () => {
    expect(resolveV1Navigation({ pathname: "/projects/proj-1" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/projects",
      settingsSearch: { projectId: "proj-1" },
    });
    expect(
      resolveV1Navigation({ pathname: "/projects/project%3Agoat2-local%3Aapi-server" }, CTX),
    ).toEqual({
      mode: "settings",
      settingsPath: "/settings/projects",
      settingsSearch: { projectId: "api-server" },
    });
    expect(resolveV1Navigation({ pathname: "/projects/unknown-key" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/projects",
      settingsSearch: {},
    });
  });

  it("routes /fleet, /usage, /decisions, user threads, and bot home threads", () => {
    expect(resolveV1Navigation({ pathname: "/fleet" }, CTX)).toEqual({ mode: "fleet" });
    expect(resolveV1Navigation({ pathname: "/usage" }, CTX)).toEqual({ mode: "usage" });
    expect(resolveV1Navigation({ pathname: "/usage/" }, CTX)).toEqual({ mode: "usage" });
    expect(resolveV1Navigation({ pathname: "/decisions" }, CTX)).toEqual({ mode: "inbox" });
    expect(resolveV1Navigation({ pathname: "/goat2-local/thread-42" }, CTX)).toEqual({
      mode: "threads",
      threadId: "thread-42",
    });
    expect(resolveV1Navigation({ pathname: "/goat2-local/t-rev" }, CTX)).toEqual({
      mode: "bots",
      botId: "reviewer",
      panelThreadId: null,
    });
  });
});

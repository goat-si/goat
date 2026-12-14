import { describe, expect, it } from "vitest";
import { threadKey } from "../host/threadIdentity.ts";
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
  it("does not navigate to a stale Providers location when clearing a settings target", () => {
    expect(resolveV1Navigation({ pathname: "/settings/providers", hashOnly: true }, CTX)).toBeNull();
    expect(resolveV1Navigation({ pathname: "/settings/providers" }, CTX)).toEqual({
      mode: "settings", settingsPath: "/settings/providers", settingsSearch: {},
    });
  });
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

  it("routes /fleet into Settings > Fleet and routes /usage, /decisions, user threads, and bot home threads", () => {
    expect(resolveV1Navigation({ pathname: "/fleet" }, CTX)).toEqual({
      mode: "settings",
      settingsPath: "/settings/fleet",
      settingsSearch: {},
    });
    expect(resolveV1Navigation({ pathname: "/usage" }, CTX)).toEqual({ mode: "usage" });
    expect(resolveV1Navigation({ pathname: "/usage/" }, CTX)).toEqual({ mode: "usage" });
    expect(resolveV1Navigation({ pathname: "/pull-requests" }, CTX)).toEqual({ mode: "pulls" });
    expect(resolveV1Navigation({ pathname: "/pull-requests/" }, CTX)).toEqual({ mode: "pulls" });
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
    expect(resolveV1Navigation({ pathname: "/m2/thread-42" }, CTX)).toEqual({
      mode: "threads",
      threadId: threadKey("thread-42", { nodeId: "m2" }),
    });
    expect(resolveV1Navigation({ pathname: "/m2/t-rev" }, CTX)).toEqual({
      mode: "threads",
      threadId: threadKey("t-rev", { nodeId: "m2" }),
    });
  });
});

it("matches only the Hub session when routing a member link", () => {
  const ctx = { ...CTX, bots: [{ botId: "ops", threadId: threadKey("chat", { nodeId: "hub" }) }] };
  expect(resolveV1Navigation({ pathname: "/hub/chat" }, ctx)).toEqual({ mode: "bots", botId: "ops", panelThreadId: null });
  expect(resolveV1Navigation({ pathname: "/goat2-local/chat" }, ctx)).toEqual({ mode: "threads", threadId: "chat" });
});

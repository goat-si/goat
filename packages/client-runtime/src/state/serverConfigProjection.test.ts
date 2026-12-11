import {
  DEFAULT_SERVER_SETTINGS,
  ServerSettings,
  ServerConfigStreamEvent,
  type ServerConfig,
  type ServerProvider,
} from "@goat2/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { applyServerConfigProjection, reuseUnchanged } from "./serverConfigProjection.ts";

const encodeSettings = Schema.encodeSync(ServerSettings);
const decodeSettings = Schema.decodeSync(ServerSettings);

describe("reuseUnchanged", () => {
  const provider = (checkedAt: string, skills: ReadonlyArray<string>) => ({
    instanceId: "claude",
    checkedAt,
    models: [{ slug: "opus", name: "Opus" }],
    skills: skills.map((name) => ({ name })),
  });

  it("takes the new value when keys or lengths change", () => {
    const previous = [provider("a", ["x"])];
    const next = reuseUnchanged(previous, [provider("a", ["x", "z"])]);
    expect(next[0]!.skills).toHaveLength(2);
    expect(next[0]!.models).toBe(previous[0]!.models);
    const dropped = reuseUnchanged({ a: 1, b: 2 }, { a: 1 });
    expect(dropped).toEqual({ a: 1 });
  });
});

describe("applyServerConfigProjection settingsUpdated", () => {
  it("keeps unchanged settings sections when one field changes", () => {
    const settings = {
      favorites: [{ provider: "claude", model: "opus" }],
      providerInstances: {
        claude: { driver: "claudeAgent", config: { launchArgs: "" } },
        codex: { driver: "codex" },
      },
    };
    const current = Option.some({
      config: { settings } as unknown as ServerConfig,
      latestEvent: {} as ServerConfigStreamEvent,
      source: "live" as const,
    });
    const next = applyServerConfigProjection(current, {
      type: "settingsUpdated",
      payload: {
        settings: {
          favorites: [{ provider: "claude", model: "opus" }],
          providerInstances: {
            claude: { driver: "claudeAgent", config: { launchArgs: "--verbose" } },
            codex: { driver: "codex" },
          },
        },
      },
    } as unknown as ServerConfigStreamEvent);
    const nextSettings = Option.getOrThrow(next).config.settings as unknown as typeof settings;
    expect(nextSettings.favorites).toBe(settings.favorites);
    expect(nextSettings.providerInstances.codex).toBe(settings.providerInstances.codex);
    expect(nextSettings.providerInstances.claude.config.launchArgs).toBe("--verbose");
  });

  it("keeps the settings object when an update repeats the current settings", () => {
    const wire = encodeSettings(DEFAULT_SERVER_SETTINGS);
    const decode = () => decodeSettings(structuredClone(wire));
    const settings = decode();
    const current = Option.some({
      config: { settings } as unknown as ServerConfig,
      latestEvent: {} as ServerConfigStreamEvent,
      source: "live" as const,
    });
    const next = applyServerConfigProjection(current, {
      type: "settingsUpdated",
      payload: { settings: decode() },
    } as ServerConfigStreamEvent);
    expect(Option.getOrThrow(next).config).toBe(Option.getOrThrow(current).config);
  });
});

describe("applyServerConfigProjection provider updates from a newer server", () => {
  const wireProvider = (instanceId: string, status: string) => ({
    instanceId,
    driver: instanceId,
    enabled: true,
    installed: true,
    version: "1.0.0",
    status,
    auth: { status: "authenticated" },
    checkedAt: "2026-10-30T00:00:00.000Z",
    models: [],
    slashCommands: [],
    skills: [],
  });
  const decodeEvent = Schema.decodeUnknownSync(ServerConfigStreamEvent);
  const applied = (wire: unknown) => {
    const providers = ["codex", "claude"].map((id) => decodeProvider(wireProvider(id, "ready")));
    const current = Option.some({
      config: { providers } as unknown as ServerConfig,
      latestEvent: {} as ServerConfigStreamEvent,
      source: "live" as const,
    });
    const next = applyServerConfigProjection(current, decodeEvent(wire));
    return Option.getOrThrow(next).config.providers.map((provider) => provider.instanceId);
  };
  const decodeProvider = (wire: unknown) =>
    (
      decodeEvent({ version: 1, type: "providerStatuses", payload: { providers: [wire] } }) as {
        readonly payload: { readonly providers: ReadonlyArray<ServerProvider> };
      }
    ).payload.providers[0]!;

  it("a changes event drops a provider this client cannot read, as a full list does", () => {
    const unreadable = wireProvider("codex", "a-status-from-a-newer-server");
    const fromFullList = applied({
      version: 1,
      type: "providerStatuses",
      payload: { providers: [unreadable, wireProvider("claude", "ready")] },
    });
    const fromChanges = applied({
      version: 1,
      type: "providerStatusChanges",
      payload: {
        instanceIds: ["codex", "claude"],
        changedInstanceIds: ["codex"],
        providers: [unreadable],
      },
    });

    expect(fromFullList).toEqual(["claude"]);
    expect(fromChanges).toEqual(fromFullList);
  });

  it("holds prior providers across a GOAT 2 empty reconnect snapshot until providerStatuses arrives, then clears on empty providerStatuses", () => {
    const providers = ["codex", "claude"].map((id) => decodeProvider(wireProvider(id, "ready")));
    const current = Option.some({
      config: {
        environment: { capabilities: { hostProviderEnablement: true } },
        providers,
      } as unknown as ServerConfig,
      latestEvent: {} as ServerConfigStreamEvent,
      source: "live" as const,
    });

    const reconnectSnapshot = applyServerConfigProjection(current, {
      version: 1,
      type: "snapshot",
      config: {
        environment: { capabilities: { hostProviderEnablement: true } },
        providers: [],
      },
    } as unknown as ServerConfigStreamEvent);
    expect(Option.getOrThrow(reconnectSnapshot).config.providers.map((p) => p.instanceId)).toEqual([
      "codex",
      "claude",
    ]);

    const clearedByLive = applyServerConfigProjection(reconnectSnapshot, {
      version: 1,
      type: "providerStatuses",
      payload: { providers: [] },
    } as unknown as ServerConfigStreamEvent);
    expect(Option.getOrThrow(clearedByLive).config.providers).toEqual([]);

    // Non-GOAT-2 hosts send providers inside snapshot directly, so empty clears immediately.
    const legacySnapshot = applyServerConfigProjection(current, {
      version: 1,
      type: "snapshot",
      config: {
        environment: { capabilities: {} },
        providers: [],
      },
    } as unknown as ServerConfigStreamEvent);
    expect(Option.getOrThrow(legacySnapshot).config.providers).toEqual([]);
  });

  it("handles a partial snapshot without a providers array without throwing", () => {
    const partial = applyServerConfigProjection(Option.none(), {
      version: 1,
      type: "snapshot",
      config: {
        settings: DEFAULT_SERVER_SETTINGS,
        environment: { serverVersion: "0.0.1", capabilities: {} },
      },
    } as unknown as ServerConfigStreamEvent);
    expect(Option.isSome(partial)).toBe(true);
    expect(Option.getOrThrow(partial).config.settings).toEqual(DEFAULT_SERVER_SETTINGS);
  });
});

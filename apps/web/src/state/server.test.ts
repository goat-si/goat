// @vitest-environment jsdom
// v1 server.updateSettings & configValueAtom in the seam: what the host can store is sent and shown; anything else is
// refused with what was not saved, and nothing changes. Desktop editors & revealInFinder feed configValueAtom reactively.
import { afterEach, describe, expect, it, vi } from "vitest";
import { AtomRegistry } from "effect/reactivity";
import { DEFAULT_SERVER_SETTINGS, ProviderInstanceId } from "@goat2/contracts";
import { goat2SettingsAtom, installProviderPort, type Goat2ProviderEntry, type ProviderPort } from "../providerPort";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { resetDesktopEditorsCacheForTest } from "./shell";
import { serverEnvironment } from "./server";

afterEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  resetDesktopEditorsCacheForTest();
  installProviderPort(null);
  vi.restoreAllMocks();
});

const setup = () => {
  const calls: Array<[string, unknown]> = [];
  const port: ProviderPort = { subscribe: () => () => {}, watch: () => () => {}, call: async (method, payload) => { calls.push([method, payload]); return {}; } };
  installProviderPort(port);
  const registry = AtomRegistry.make();
  registry.set(goat2SettingsAtom, DEFAULT_SERVER_SETTINGS);
  const run = (input: unknown) => serverEnvironment.updateSettings.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: input as never });
  return { calls, registry, run };
};

describe("seam updateSettings", () => {
  it("sends v1's registry wizard instance to the host (agent kept, wizard defaults dropped) and shows it", async () => {
    const { calls, registry, run } = setup();
    const r = await run({ patch: {}, providerInstanceMutation: { operation: "create", instanceId: "acpRegistry_kiro_cli",
      instance: { driver: "acpRegistry", enabled: true, displayName: "Kiro CLI", config: { agentId: "kiro", distribution: "auto", registryIconUrl: "https://cdn.agentclientprotocol.com/registry/v1/latest/kiro.svg" } } } });
    expect(r._tag, String((r as unknown as { cause?: unknown }).cause)).toBe("Success");
    expect(calls).toEqual([["goat2.setProviderInstance", { instanceId: "acpRegistry_kiro_cli", driver: "acpRegistry", enabled: true, displayName: "Kiro CLI", acpAgentId: "kiro" }]]);
    expect(registry.get(goat2SettingsAtom).providerInstances[ProviderInstanceId.make("acpRegistry_kiro_cli")]).toBeDefined();
  });
  it("an on/off toggle is sent", async () => {
    const { calls, run } = setup();
    expect((await run({ patch: {}, providerInstanceMutation: { operation: "upsert", instanceId: "grok", instance: { driver: "grok", enabled: false } } }))._tag).toBe("Success");
    expect(calls).toEqual([["goat2.setProviderInstance", { instanceId: "grok", driver: "grok", enabled: false }]]);
  });
  it("wires operation: remove to goat2.deleteProviderInstance and removes the instance locally", async () => {
    const { calls, registry, run } = setup();
    const grok = ProviderInstanceId.make("grok");
    registry.set(goat2SettingsAtom, {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: { [grok]: { driver: "grok", enabled: true } } as never,
    });
    const removal = await run({ patch: {}, providerInstanceMutation: { operation: "remove", instanceId: "grok" } });
    expect(removal._tag, String((removal as unknown as { cause?: unknown }).cause)).toBe("Success");
    expect(calls).toEqual([["goat2.deleteProviderInstance", { instanceId: "grok" }]]);
    expect(registry.get(goat2SettingsAtom).providerInstances[grok]).toBeUndefined();
  });
  it("settings the host does not store are refused, nothing sent or changed", async () => {
    const { calls, registry, run } = setup();
    const binary = await run({ patch: {}, providerInstanceMutation: { operation: "upsert", instanceId: "codex", instance: { driver: "codex", config: { binaryPath: "/opt/bin/codex" } } } });
    expect(binary._tag).toBe("Failure");
    expect(String((binary as unknown as { cause: unknown }).cause)).toMatch(/GOAT does not save this setting yet: providerInstances.codex/);
    const removeWithUnsupported = await run({ patch: { enableAssistantStreaming: false }, providerInstanceMutation: { operation: "remove", instanceId: "grok" } });
    expect(removeWithUnsupported._tag).toBe("Failure");
    const other = await run({ patch: { enableAssistantStreaming: false } });
    expect(other._tag).toBe("Failure");
    expect(calls).toEqual([]);
    expect(registry.get(goat2SettingsAtom)).toEqual(DEFAULT_SERVER_SETTINGS);
  });
  it("a provider frame that lands while the host answers is kept; only the sent instance is laid on top (review 4)", async () => {
    const { registry, run } = setup();
    const pi = ProviderInstanceId.make("pi");
    installProviderPort({ subscribe: () => () => {}, watch: () => () => {}, call: async () => {
      const s = registry.get(goat2SettingsAtom);
      registry.set(goat2SettingsAtom, { ...s, providerInstances: { ...s.providerInstances, [pi]: { driver: "pi", enabled: false } } as never });
      return {};
    } });
    const r = await run({ patch: {}, providerInstanceMutation: { operation: "upsert", instanceId: "grok", instance: { driver: "grok", enabled: false } } });
    expect(r._tag).toBe("Success");
    const instances = registry.get(goat2SettingsAtom).providerInstances;
    expect(instances[pi]).toMatchObject({ driver: "pi", enabled: false });
    expect(instances[ProviderInstanceId.make("grok")]).toMatchObject({ driver: "grok", enabled: false });
  });
  it("a frame for the same instance that lands while the host answers wins over the sent value (review 5)", async () => {
    const { registry, run } = setup();
    const grok = ProviderInstanceId.make("grok");
    installProviderPort({ subscribe: () => () => {}, watch: () => () => {}, call: async () => {
      const s = registry.get(goat2SettingsAtom);
      registry.set(goat2SettingsAtom, { ...s, providerInstances: { ...s.providerInstances, [grok]: { driver: "grok", enabled: true, displayName: "Grok (other window)" } } as never });
      return {};
    } });
    const r = await run({ patch: {}, providerInstanceMutation: { operation: "upsert", instanceId: "grok", instance: { driver: "grok", enabled: false } } });
    expect(r._tag).toBe("Success");
    expect(registry.get(goat2SettingsAtom).providerInstances[grok]).toMatchObject({ enabled: true, displayName: "Grok (other window)" });
  });
  it("a frame that changes the instance and another that changes it back still count as the host's word (review 6)", async () => {
    const { registry, run } = setup();
    const grok = ProviderInstanceId.make("grok");
    const start = registry.get(goat2SettingsAtom);
    installProviderPort({ subscribe: () => () => {}, watch: () => () => {}, call: async () => {
      registry.set(goat2SettingsAtom, { ...start, providerInstances: { ...start.providerInstances, [grok]: { driver: "grok", enabled: true, displayName: "Grok 2" } } as never });
      registry.set(goat2SettingsAtom, start);
      return {};
    } });
    const r = await run({ patch: {}, providerInstanceMutation: { operation: "upsert", instanceId: "grok", instance: { driver: "grok", enabled: false } } });
    expect(r._tag).toBe("Success");
    expect(registry.get(goat2SettingsAtom).providerInstances[grok]).toBeUndefined();
  });
});

describe("seam configValueAtom desktop editors & revealInFinder", () => {
  const sampleProvider: Goat2ProviderEntry = {
    instanceId: "codex",
    driver: "codex",
    enabled: true,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated" },
      models: [],
      checkedAt: "2026-12-01T00:00:00.000Z",
    },
  };

  it("populates availableEditors reactively when getAvailableEditors resolves and exposes shellRevealInFileManager", async () => {
    let resolveEditors!: (value: { editors: string[]; revealKind: "finder" }) => void;
    const editorsPromise = new Promise<{ editors: string[]; revealKind: "finder" }>((resolve) => {
      resolveEditors = resolve;
    });
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      getAvailableEditors: vi.fn(() => editorsPromise),
      revealInFinder: vi.fn(async () => {}),
    };
    resetDesktopEditorsCacheForTest();

    installProviderPort({
      subscribe: (listener) => {
        listener([sampleProvider]);
        return () => {};
      },
      watch: () => () => {},
      call: async () => ({}),
    });

    const registry = AtomRegistry.make();
    const seen: Array<{ editors: ReadonlyArray<string>; reveal?: boolean | undefined; kind?: string | undefined }> = [];
    const unsubscribe = registry.subscribe(
      serverEnvironment.configValueAtom(GOAT2_ENVIRONMENT_ID),
      (config) => {
        if (config) {
          seen.push({
            editors: config.availableEditors ?? [],
            reveal: config.shellRevealInFileManager,
            kind: config.shellRevealInFileManagerKind,
          });
        }
      },
      { immediate: true },
    );

    expect(seen.at(-1)).toEqual({ editors: [], reveal: true, kind: undefined });

    resolveEditors({ editors: ["cursor", "vscode", "file-manager"], revealKind: "finder" });
    await vi.waitFor(() => {
      expect(seen.at(-1)).toEqual({
        editors: ["cursor", "vscode", "file-manager"],
        reveal: true,
        kind: "finder",
      });
    });

    unsubscribe();
  });

  it("sets shellRevealInFileManager to false and availableEditors to [] without a desktop bridge", () => {
    resetDesktopEditorsCacheForTest();
    installProviderPort({
      subscribe: (listener) => {
        listener([sampleProvider]);
        return () => {};
      },
      watch: () => () => {},
      call: async () => ({}),
    });

    const registry = AtomRegistry.make();
    const config = registry.get(serverEnvironment.configValueAtom(GOAT2_ENVIRONMENT_ID));
    expect(config).not.toBeNull();
    expect(config?.availableEditors).toEqual([]);
    expect(config?.shellRevealInFileManager).toBe(false);
    expect(config?.shellRevealInFileManagerKind).toBeUndefined();
  });
});

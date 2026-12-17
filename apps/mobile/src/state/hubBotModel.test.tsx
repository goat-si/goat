// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  capabilities: { loaded: true, capabilities: ["hub_bot_model"] as string[] },
  scopes: new Set(["settings:write", "orchestration:operate"]),
  read: vi.fn(),
}));

vi.mock("./goat2PhoneCapabilities", () => ({
  useGoat2PhoneCapabilities: (environmentId: unknown) =>
    environmentId === null ? { loaded: false, capabilities: [] } : harness.capabilities,
}));
vi.mock("./session", () => ({
  useEnvironmentScope: (environmentId: unknown, scope: string) => environmentId !== null && harness.scopes.has(scope),
}));
vi.mock("./projects", () => ({ projectEnvironment: { readMachineNewThreadOptions: "read" } }));
vi.mock("./use-atom-command", () => ({ useAtomCommand: () => harness.read }));

import { HUB_BOT_MODEL_RETRY_MS, hubBotModelRoute, hubServerConfig, useHubBotModel } from "./hubBotModel";

const owner = { clusterId: "cluster", nodeId: "hub-node", generation: "7", rosterRevision: "4" };
const secondary = EnvironmentId.make("secondary");
const hostConfig = {
  environment: { capabilities: {} },
  providers: [{ instanceId: "claudeAgent" }],
  settings: { providerInstances: { claudeAgent: { driver: "claudeAgent", enabled: true, config: {} } } },
} as never;

describe("hubBotModelRoute", () => {
  const base = {
    environmentId: "secondary",
    owner,
    capabilities: ["hub_bot_model"],
    canWriteSettings: true,
    canOperate: true,
  };

  it("names the Hub and the four owner fields for an owner phone on a relaying secondary", () => {
    expect(hubBotModelRoute(base)).toEqual({
      hub: { nodeId: "hub-node", name: "hub-node" },
      expectedPoolOwner: owner,
    });
    const withRoster = { ...owner, v: 1, phase: "ready", roster: { "origin/goat": "goat" } };
    expect(hubBotModelRoute({ ...base, owner: withRoster })?.expectedPoolOwner).toEqual(owner);
  });

  it("has no route on the Hub itself, outside a Pool, on an older secondary or without both scopes", () => {
    expect(hubBotModelRoute({ ...base, environmentId: "hub-node" })).toBeNull();
    expect(hubBotModelRoute({ ...base, owner: null })).toBeNull();
    expect(hubBotModelRoute({ ...base, capabilities: [] })).toBeNull();
    expect(hubBotModelRoute({ ...base, canWriteSettings: false })).toBeNull();
    expect(hubBotModelRoute({ ...base, canOperate: false })).toBeNull();
  });
});

describe("useHubBotModel", () => {
  afterEach(() => {
    vi.useRealTimers();
    harness.read.mockReset();
    harness.scopes = new Set(["settings:write", "orchestration:operate"]);
  });

  async function mount(environmentId: EnvironmentId | null, hubOwner: typeof owner | null) {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const seen: { value: ReturnType<typeof useHubBotModel> } = { value: null };
    function Probe() {
      seen.value = useHubBotModel(environmentId, hubOwner, hostConfig);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Probe />));
    return { seen, root };
  }

  it("reads the Hub's providers through the paired secondary and retries a failed read", async () => {
    vi.useFakeTimers();
    const providers = [{ instanceId: "codex", driver: "codex", enabled: true, models: [] }];
    harness.read
      .mockResolvedValueOnce({ _tag: "Failure" })
      .mockResolvedValueOnce({ _tag: "Success", value: { providers, projects: [], addProject: false } });
    const { seen, root } = await mount(secondary, owner);
    expect(harness.read).toHaveBeenCalledWith({
      environmentId: secondary,
      input: { machine: { nodeId: "hub-node", name: "hub-node" } },
    });
    expect(seen.value).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(HUB_BOT_MODEL_RETRY_MS);
    });
    expect(harness.read).toHaveBeenCalledTimes(2);
    expect(seen.value?.serverConfig.providers).toEqual(providers);
    expect(seen.value?.route.expectedPoolOwner).toEqual(owner);
    await act(async () => root.unmount());
  });

  it("reads nothing on the Hub itself or for a pairing without the scopes", async () => {
    let view = await mount(EnvironmentId.make("hub-node"), owner);
    expect(view.seen.value).toBeNull();
    await act(async () => view.root.unmount());
    harness.scopes = new Set(["settings:write"]);
    view = await mount(secondary, owner);
    expect(view.seen.value).toBeNull();
    await act(async () => view.root.unmount());
    expect(harness.read).not.toHaveBeenCalled();
  });
});

describe("hubServerConfig", () => {
  it("lists the Hub's instances as the Hub enables them, with the custom models it reports", () => {
    const providers = [
      {
        instanceId: "codex_hub",
        driver: "codex",
        enabled: true,
        models: [
          { slug: "built-in", name: "Built In", isCustom: false },
          { slug: "hub-custom", name: "Hub Custom", isCustom: true },
        ],
      },
      { instanceId: "grok_off", driver: "grok", enabled: false, models: [] },
    ] as never;
    const shown = hubServerConfig(hostConfig, providers) as unknown as {
      providers: unknown[];
      settings: { providerInstances: Record<string, { enabled: boolean; config: { customModels: unknown[] } }> };
    };
    expect(shown.providers).toEqual(providers);
    // This host's own instance settings are not the Hub's.
    expect(Object.keys(shown.settings.providerInstances)).toEqual(["codex_hub", "grok_off"]);
    expect(shown.settings.providerInstances.codex_hub).toMatchObject({
      enabled: true,
      config: { customModels: [{ slug: "hub-custom", name: "Hub Custom" }] },
    });
    expect(shown.settings.providerInstances.grok_off?.enabled).toBe(false);
  });
});

// @vitest-environment jsdom
import { resolveGoatBotHomeSelection, type GoatBotEnvironmentInput } from "@goat2/client-runtime/goatBot";
import {
  DEFAULT_SERVER_SETTINGS,
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  type ServerSettings,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const envId = EnvironmentId.make("env-home");
const codex = ProviderInstanceId.make("codex");

const providerSpecs = [
  { id: "codex", driver: "codex", slug: "luna", name: "GPT-6-Luna" },
  { id: "claudeAgent", driver: "claudeAgent", slug: "claude-opus-5-5", name: "Claude Opus 5.5" },
  { id: "antigravity", driver: "antigravity", slug: "gemini-3.5-pro", name: "Gemini 3.5 Pro" },
  { id: "grok", driver: "grok", slug: "grok-code", name: "Grok Code" },
  { id: "cursor", driver: "cursor", slug: "composer-2", name: "Composer 2" },
  { id: "opencode", driver: "opencode", slug: "openai/gpt-5", name: "GPT-5 (OpenAI)" },
  { id: "pi", driver: "pi", slug: "default", name: "Pi settings model" },
] as const;

const allProviders: ServerProvider[] = providerSpecs.map((spec) => ({
  instanceId: ProviderInstanceId.make(spec.id),
  driver: ProviderDriverKind.make(spec.driver),
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-01-01T00:00:00.000Z",
  models: [
    { slug: spec.slug, name: spec.name, isCustom: false, isDefault: true, capabilities: null },
  ],
  slashCommands: [],
  skills: [],
}));

const enabledInstances = Object.fromEntries(
  providerSpecs.map((spec) => [
    spec.id,
    { driver: ProviderDriverKind.make(spec.driver), enabled: true, config: {} },
  ]),
);

const harness = vi.hoisted(() => ({
  updateBotCmd: { permissionAtom: () => "updateBotPermission" },
  updateSettings: vi.fn(async (..._args: unknown[]) => ({ _tag: "Success" as string })),
  updateBot: vi.fn(async (..._args: unknown[]) => ({ _tag: "Success" as string })),
  alert: vi.fn(),
  canWrite: true,
  mayUpdateBot: true,
  supportsBotModelEdit: true,
  selection: null as ServerSettings["goatBotModelSelection"],
  mainDefaultModelSelection: null as ServerSettings["goatBotModelSelection"],
  /** Set: the connected machines, resolved as the app does; unset: a claimed, connected Home. */
  machines: null as ReadonlyArray<GoatBotEnvironmentInput> | null,
  /** Set: the phone reaches the Hub through this secondary with that Pool owner. */
  hubOwner: null as { clusterId: string; nodeId: string; generation: string; rosterRevision: string } | null,
  /** What state/hubBotModel answers for that owner (null: no route, or the Hub's models are not read yet). */
  hubProviders: null as ServerProvider[] | null,
  hubSeenOwner: undefined as unknown,
  hubSnapshot: { owner: null as unknown, map: new Map() as ReadonlyMap<string, unknown> },
}));

vi.mock("react-native", () => ({ Alert: { alert: harness.alert } }));
vi.mock("./mobilePoolOwner", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./mobilePoolOwner")>()),
  localBotCommandsAllowed: () => harness.hubOwner === null,
  subscribePoolOwners: () => () => {},
  // A store snapshot is stable until it changes (useSyncExternalStore compares it).
  poolOwnerSnapshot: () => {
    if (harness.hubSnapshot.owner !== harness.hubOwner) {
      harness.hubSnapshot = {
        owner: harness.hubOwner,
        map: new Map(harness.hubOwner === null ? [] : [[envId, { value: { owner: harness.hubOwner } }]]),
      };
    }
    return harness.hubSnapshot.map;
  },
}));
vi.mock("../../state/hubBotModel", async () => {
  const { hubServerConfig } = await import("../../state/hubBotModelRoute");
  return {
    useHubBotModel: (_environmentId: unknown, owner: typeof harness.hubOwner, config: never) => {
      harness.hubSeenOwner = owner;
      if (!owner || harness.hubProviders === null) return null;
      const { clusterId, nodeId, generation, rosterRevision } = owner;
      return {
        route: { hub: { nodeId, name: nodeId }, expectedPoolOwner: { clusterId, generation, rosterRevision, nodeId } },
        serverConfig: hubServerConfig(config, harness.hubProviders),
      };
    },
  };
});
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => (atom === "updateBotPermission" ? harness.mayUpdateBot : false),
}));
vi.mock("../../state/channels", () => ({
  channelEnvironment: {
    updateBot: harness.updateBotCmd,
  },
}));
vi.mock("../../state/server", () => ({ serverEnvironment: { updateSettings: "updateSettings" } }));
vi.mock("../../state/session", () => ({ readEnvironmentScope: () => harness.canWrite }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: unknown) =>
    command === harness.updateBotCmd ? harness.updateBot : harness.updateSettings,
}));
vi.mock("./useMobileBotRoster", () => ({
  useMobileGoatBotMember: () => ({
    main: {
      botId: "main",
      name: "GOAT Bot",
      defaultModelSelection: harness.mainDefaultModelSelection,
    },
  }),
}));
vi.mock("./useMobileGoatBotHomeSettings", () => ({
  useMobileGoatBotHomeSettings: () => {
    const writableIds = harness.canWrite ? new Set([envId]) : new Set();
    if (harness.machines !== null)
      return {
        ...resolveGoatBotHomeSelection(harness.machines, null),
        environments: harness.machines,
        botRef: null,
        writableIds,
      };
    return {
      supported: true,
      resolution: { state: "claimed", homeConnected: true, claim: { environmentId: envId } },
      environments: [],
      botRef: null,
      writableIds,
    };
  },
}));
vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => ({
    environment: {
      capabilities: {
        goatBotMemberModelEdit: harness.supportsBotModelEdit,
      },
    },
    settings: {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: enabledInstances,
      defaultModelSelection: { instanceId: codex, model: "luna" },
      goatBotModelSelection: harness.selection,
    },
    providers: allProviders,
  }),
}));

import { useMobileGoatBotModelMenu } from "./useMobileGoatBotModel";
import { mobileGoatBotEnvironmentInput } from "./mobileGoatBotEnvironments";

type MainMenu = NonNullable<ReturnType<typeof useMobileGoatBotModelMenu>>;

async function renderMenuOrNull(): Promise<MainMenu | null> {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  let menu: MainMenu | null = null;
  function Probe() {
    menu = useMobileGoatBotModelMenu();
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe />));
  await act(async () => root.unmount());
  return menu;
}

async function renderMenu(): Promise<MainMenu> {
  const menu = await renderMenuOrNull();
  if (menu === null) throw new Error("Main bot model menu did not render.");
  return menu;
}

/** A GOAT 2 host as the app reads it: the channel ledger and bot task threads, no Home claims. */
function goat2Machine(connected: boolean): GoatBotEnvironmentInput {
  return mobileGoatBotEnvironmentInput({
    environmentId: envId,
    label: "jun's MacBook Pro",
    connection: { phase: connected ? "connected" : "offline" },
    serverConfig: {
      environment: {
        label: "jun's MacBook Pro",
        capabilities: { repositoryIdentity: true, channelLedger: true, goatBotTaskThreads: true },
      },
      settings: {} as never,
    },
  });
}

it("shows the main bot's model chip on a connected GOAT 2 host, which takes no Home claims", async () => {
  harness.canWrite = false;
  harness.mayUpdateBot = true;
  harness.supportsBotModelEdit = true;
  harness.selection = null;
  harness.mainDefaultModelSelection = {
    instanceId: ProviderInstanceId.make("claudeAgent"),
    model: "claude-opus-5-5",
  };
  harness.updateBot.mockClear();
  harness.machines = [goat2Machine(true)];
  try {
    const menu = await renderMenu();
    expect(menu.label).toBe("Claude Opus 5.5");
    expect(menu.provider).toBe("claudeAgent");
    expect(menu.disabled).toBe(false);
    await act(async () => menu.select("codex:luna"));
    expect(harness.updateBot).toHaveBeenLastCalledWith({
      environmentId: envId,
      input: { botId: "main", defaultModelSelection: { instanceId: codex, model: "luna" } },
    });
    // Offline, the chip waits for the machine rather than offering a stale menu.
    harness.machines = [goat2Machine(false)];
    expect(await renderMenuOrNull()).toBeNull();
  } finally {
    harness.machines = null;
  }
});

it("switches the main bot across all seven providers via channel.updateBot on GOAT 2 without hitting denied server.updateSettings", async () => {
  harness.canWrite = false;
  harness.mayUpdateBot = true;
  harness.supportsBotModelEdit = true;
  harness.selection = null;
  harness.mainDefaultModelSelection = null;
  harness.updateBot.mockClear();
  harness.updateSettings.mockClear();
  harness.alert.mockClear();

  for (const spec of providerSpecs) {
    const menu = await renderMenu();
    expect(menu.disabled).toBe(false);
    await act(async () => menu.select(`${spec.id}:${spec.slug}`));
    expect(harness.updateBot).toHaveBeenLastCalledWith({
      environmentId: envId,
      input: {
        botId: "main",
        defaultModelSelection: {
          instanceId: ProviderInstanceId.make(spec.id),
          model: spec.slug,
        },
      },
    });
  }
  expect(harness.updateSettings).not.toHaveBeenCalled();

  // On update_bot hosts, Automatic is omitted from the menu and attempting to clear fails honestly
  // instead of sending a silent no-op update_bot.
  harness.mainDefaultModelSelection = {
    instanceId: ProviderInstanceId.make("claudeAgent"),
    model: "claude-opus-5-5",
  };
  const claudeMenu = await renderMenu();
  expect(claudeMenu.label).toBe("Claude Opus 5.5");
  expect(claudeMenu.items.some((item) => item.id === "automatic")).toBe(false);
  const callCountBefore = harness.updateBot.mock.calls.length;
  await act(async () => claudeMenu.select("automatic"));
  expect(harness.updateBot).toHaveBeenCalledTimes(callCountBefore);
  expect(harness.updateSettings).not.toHaveBeenCalled();
  expect(harness.alert).toHaveBeenCalledTimes(1);
});

it("falls back to server.updateSettings on older servers without goatBotMemberModelEdit", async () => {
  harness.canWrite = true;
  harness.mayUpdateBot = false;
  harness.supportsBotModelEdit = false;
  harness.selection = null;
  harness.mainDefaultModelSelection = null;
  harness.updateBot.mockClear();
  harness.updateSettings.mockClear();
  harness.alert.mockClear();

  const menu = await renderMenu();
  expect(menu.disabled).toBe(false);
  await act(async () => menu.select("claudeAgent:claude-opus-5-5"));
  expect(harness.updateSettings).toHaveBeenLastCalledWith({
    environmentId: envId,
    input: {
      patch: {
        goatBotModelSelection: {
          instanceId: ProviderInstanceId.make("claudeAgent"),
          model: "claude-opus-5-5",
        },
      },
    },
  });
  expect(harness.updateBot).not.toHaveBeenCalled();
});

it("alerts when saving a main bot provider switch fails", async () => {
  harness.canWrite = false;
  harness.mayUpdateBot = true;
  harness.supportsBotModelEdit = true;
  harness.selection = null;
  harness.mainDefaultModelSelection = null;
  harness.updateBot.mockClear();
  harness.alert.mockClear();
  harness.updateBot.mockResolvedValueOnce({ _tag: "Failure" });

  const menu = await renderMenu();
  await act(async () => menu.select("grok:grok-code"));
  expect(harness.alert).toHaveBeenCalledWith(
    "Couldn't change GOAT Bot's model",
    "Try again in a moment.",
  );
});

it("saves explicit effort on the inherited model only after selection", async () => {
  harness.canWrite = false;
  harness.mayUpdateBot = true;
  harness.supportsBotModelEdit = true;
  harness.mainDefaultModelSelection = null;
  harness.updateBot.mockClear();
  const menu = await renderMenu();
  expect(harness.updateBot).not.toHaveBeenCalled();
  const selection = { instanceId: codex, model: "luna", options: [{ id: "reasoningEffort", value: "high" }] };
  await act(async () => (menu as unknown as { selectSelection: (s: unknown) => void }).selectSelection(selection));
  expect(harness.updateBot).toHaveBeenCalledWith({ environmentId: envId, input: { botId: "main", defaultModelSelection: selection } });
});

// An instance only the Hub has: this host's settings do not list it, the Hub's entry says it is enabled.
const hubInstance = ProviderInstanceId.make("codex_hub");
const hubProviders: ServerProvider[] = [
  {
    ...allProviders[0]!,
    instanceId: hubInstance,
    models: [
      { slug: "hub-only", name: "Hub Only Model", isCustom: false, isDefault: true, capabilities: null },
      { slug: "hub-fast", name: "Hub Fast Model", isCustom: false, isDefault: false, capabilities: null },
      // Custom on the Hub: this host's settings do not list it.
      { slug: "hub-custom", name: "Hub Custom", isCustom: true, isDefault: false, capabilities: null },
    ],
  },
];

it("through a secondary, lists the Hub's own models and sends the change with the Pool owner it saw", async () => {
  harness.canWrite = false;
  harness.mayUpdateBot = false;
  harness.supportsBotModelEdit = false;
  harness.selection = null;
  harness.mainDefaultModelSelection = { instanceId: hubInstance, model: "hub-only" };
  harness.updateBot.mockClear();
  harness.updateSettings.mockClear();
  harness.hubOwner = { clusterId: "cluster", nodeId: "hub-node", generation: "7", rosterRevision: "4" };
  harness.hubProviders = hubProviders;
  try {
    const menu = await renderMenu();
    expect(harness.hubSeenOwner).toEqual(harness.hubOwner);
    expect(menu.disabled).toBe(false);
    expect(menu.label).toBe("Hub Only Model");
    const ids = menu.items.map((item) => item.id);
    expect(ids).toContain("codex_hub:hub-only");
    // The secondary's own providers are not offered: the bot runs on the Hub.
    expect(ids.some((id) => id.startsWith("claudeAgent:"))).toBe(false);
    expect(ids).not.toContain("automatic");
    expect(ids).toContain("codex_hub:hub-fast");
    expect(ids).toContain("codex_hub:hub-custom");
    // The model settings sheet lists the Hub's providers too.
    expect(menu.selectSelection).toBeTypeOf("function");
    expect(menu.serverConfig?.providers.map((provider) => provider.instanceId)).toEqual([hubInstance]);
    await act(async () => menu.select("codex_hub:hub-fast"));
    expect(harness.updateBot).toHaveBeenLastCalledWith({
      environmentId: envId,
      input: {
        botId: "main",
        defaultModelSelection: { instanceId: hubInstance, model: "hub-fast" },
        expectedPoolOwner: { clusterId: "cluster", nodeId: "hub-node", generation: "7", rosterRevision: "4" },
      },
    });
    expect(harness.updateSettings).not.toHaveBeenCalled();

    // A refusal keeps the host's words (an older Hub here).
    harness.alert.mockClear();
    const outdated = "Hub runs an older GOAT 2; update it to set up its bots and channels from this machine";
    harness.updateBot.mockResolvedValueOnce({
      _tag: "Failure",
      cause: Cause.fail({ reason: "delivery_failed", deliverableProblem: outdated }),
    } as never);
    await act(async () => menu.select("codex_hub:hub-fast"));
    expect(harness.alert).toHaveBeenCalledWith("Couldn't change GOAT Bot's model", outdated);
  } finally {
    harness.hubOwner = null;
    harness.hubProviders = null;
  }
});

it("through a secondary, stays hidden until the host relays the change and the Hub's models are read", async () => {
  harness.canWrite = true;
  harness.mayUpdateBot = true;
  harness.supportsBotModelEdit = true;
  harness.mainDefaultModelSelection = { instanceId: codex, model: "luna" };
  harness.updateBot.mockClear();
  harness.updateSettings.mockClear();
  harness.hubOwner = { clusterId: "cluster", nodeId: "hub-node", generation: "7", rosterRevision: "4" };
  // No route (older secondary, missing scope) or the Hub's models not read yet: no menu, nothing sent.
  harness.hubProviders = null;
  try {
    expect(await renderMenuOrNull()).toBeNull();
    expect(harness.updateBot).not.toHaveBeenCalled();
    expect(harness.updateSettings).not.toHaveBeenCalled();
  } finally {
    harness.hubOwner = null;
  }
});

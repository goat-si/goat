// @vitest-environment jsdom
import type { HostStatus } from "@goat2/client";
import { BotId, DEFAULT_SERVER_SETTINGS, EnvironmentId, ProviderDriverKind, ProviderInstanceId } from "@goat2/contracts";
import { Cause } from "effect";
import { act, useRef } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

import { goatBotModelPillMenu } from "./goatBotModelPillMenu";
import { useGoatBotSettingsSheet } from "./useGoatBotSettingsSheet";
import { expectedOwner, mobilePoolObserver, mobilePoolRoute } from "./mobilePoolOwner";
import { useMobileGoatBotModelMenu } from "./useMobileGoatBotModel";
import { useMobileGoatBotMemberModelMenu } from "./useMobileGoatBotMemberModel";

const environmentId = EnvironmentId.make("secondary");
const source = { environmentId, connected: true, primary: true, supportsChannelLedger: true };
const owner = {
  nodeId: "hub", generation: "1", rosterRevision: "2", clusterId: "fleet", v: 1, phase: "ready",
  roster: { "origin/main": "physical", "origin/ops": "helper" },
} as const;
const status: HostStatus = {
  type: "host_status", subId: "status", remoteBots: true,
  poolOwner: owner, poolMain: { nodeId: "hub", botId: "physical" },
  pressure: { level: "ok", since: "now", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
  disk: { level: "ok", since: "now", availableBytes: 100, totalBytes: 200 },
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
};
const selection = { instanceId: ProviderInstanceId.make("codex"), model: "current" };
const main = { environmentId, botId: BotId.make("physical"), name: "Main", defaultModelSelection: selection };
const member = { ...main, botId: BotId.make("helper"), name: "Ops" };
const provider = (slug: string) => ({
  instanceId: selection.instanceId, driver: ProviderDriverKind.make("codex"), enabled: true,
  installed: true, status: "ready", auth: { status: "authenticated" },
  models: ["current", slug].map(model => ({ slug: model, name: model + " model", isCustom: false })),
});
const config = {
  environment: { capabilities: { goatBotMemberModelEdit: true, hostProviderEnablement: true } },
  settings: DEFAULT_SERVER_SETTINGS, providers: [provider("local")],
};
const mocks = vi.hoisted(() => ({
  present: vi.fn(), read: vi.fn(), update: vi.fn(), settings: vi.fn(), command: { permissionAtom: () => true },
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({}), useFocusEffect: () => {} }));
vi.mock("../threads/existing-thread-settings-route", () => ({
  useExistingThreadSettingsRoutePresentation: () => ({ present: mocks.present, clear: vi.fn() }),
}));
vi.mock("../threads/use-thread-settings-sheet-presentation", () => ({
  useThreadSettingsSheetPresentation: () => ({ open: vi.fn(), isVisible: false, isActive: false }),
}));
vi.mock("react-native", () => ({ Alert: { alert: vi.fn() } }));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => true }));
vi.mock("../../state/channels", () => ({ channelEnvironment: { updateBot: mocks.command } }));
vi.mock("../../state/server", () => ({ serverEnvironment: { updateSettings: "settings" } }));
vi.mock("../../state/session", () => ({ readEnvironmentScope: () => true }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => ({ connection: { phase: "connected" } }) } }));
vi.mock("../../state/machine-new-thread-options", () => ({ readMachineNewThreadOptionsCommand: "read" }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: unknown) => command === "read" ? mocks.read
    : command === mocks.command ? mocks.update : mocks.settings,
}));
vi.mock("@goat2/client-runtime/state/runtime", async importOriginal => ({
  ...await importOriginal<typeof import("@goat2/client-runtime/state/runtime")>(),
  runAtomCommand: (_registry: unknown, _command: unknown, input: unknown) => mocks.update(input),
}));
vi.mock("../../state/presentation", () => ({
  environmentPresentations: { presentationAtom: () => "presentation" },
  useEnvironmentPresentation: () => ({ presentation: { connection: { phase: "connected" } } }),
}));
vi.mock("../../state/entities", () => ({ useEnvironmentServerConfig: () => config }));
vi.mock("../../state/environments", () => ({ useEnvironments: () => ({
  environments: [source], presentationById: new Map([[environmentId, { serverConfig: config }]]),
}) }));
vi.mock("./useMobileGoatBotHomeSettings", () => ({ useMobileGoatBotHomeSettings: () => ({
  supported: true, resolution: { state: "claimed", homeConnected: true, claim: { environmentId } },
  environments: [source], writableIds: new Set([environmentId]), botRef: null,
}) }));
vi.mock("./useMobileBotRoster", () => ({ useMobileGoatBotMember: () => {
  const poolRoute = mobilePoolRoute([source], source);
  return { poolRoute, main: poolRoute ? main : null,
    listedBots: [main, member], isRosterCurrent: () => true };
} }));

async function menus(frame: HostStatus, reason?: string) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.clearAllMocks();
  mocks.read.mockResolvedValue(reason ? { _tag: "Failure", cause: Cause.fail({ reason }) }
    : { _tag: "Success", value: { providers: [provider("hub-only")] } });
  mocks.update.mockResolvedValue({ _tag: "Success" });
  const observer = mobilePoolObserver(environmentId);
  observer.hello(environmentId);
  observer.apply();
  observer.status(frame);
  let header!: ReturnType<typeof useMobileGoatBotModelMenu>;
  let ops!: ReturnType<typeof useMobileGoatBotMemberModelMenu>;
  let open: ReturnType<typeof useGoatBotSettingsSheet>;
  function Probe() {
    header = useMobileGoatBotModelMenu();
    ops = useMobileGoatBotMemberModelMenu(member, "Main", header?.relay);
    open = useGoatBotSettingsSheet({
      menu: goatBotModelPillMenu(ops, header, true), ownerId: "member", editorRef: useRef(null),
      prompt: "", onPromptChange: vi.fn(), runtimeMode: null,
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe />));
  return { header, ops, observer, open: () => open?.(), close: async () => {
    await act(async () => root.unmount());
    observer.close();
    vi.unstubAllGlobals();
  } };
}

it("shows only Hub models and saves both physical bots through the secondary until ownership changes", async () => {
  const { header, ops, observer, close } = await menus(status);
  try {
    expect(header?.disabled).toBe(false);
    expect(ops?.canChange).toBe(true);
    expect(mocks.read).toHaveBeenCalledExactlyOnceWith({
      environmentId, input: { machine: { nodeId: "hub", name: "hub" } },
    });
    for (const [menu, bot] of [[header, main], [ops, member]] as const) {
      expect(menu?.selection).toEqual(selection);
      expect(menu?.items.map(item => item.id)).toEqual(["codex:current", "codex:hub-only"]);
      expect(menu?.relay?.config.providers).toEqual([provider("hub-only")]);
      await act(async () => menu?.select("codex:hub-only"));
      expect(mocks.update).toHaveBeenLastCalledWith({
        environmentId, input: { botId: bot.botId, expectedPoolOwner: expectedOwner(owner),
          defaultModelSelection: { ...selection, model: "hub-only" } },
      });
    }
    observer.status({ ...status, poolOwner: { ...owner, generation: "2" } });
    await act(async () => {
      header?.select("codex:hub-only");
      ops?.select("codex:hub-only");
    });
    expect(mocks.update).toHaveBeenCalledTimes(2);
    expect(mocks.settings).not.toHaveBeenCalled();
  } finally { await close(); }
});

it("opens the shared member settings sheet with the Hub catalog and saves effort there", async () => {
  const { open, close } = await menus(status);
  try {
    await act(async () => open());
    const session = mocks.present.mock.calls.at(-1)?.[0];
    expect(session.providerGroups).toMatchObject([{ models: [
      { selection }, { selection: { ...selection, model: "hub-only" } },
    ] }]);
    const options = [{ id: "reasoningEffort", value: "high" }];
    await act(async () => session.onUpdateOptionSelections(options));
    expect(mocks.update).toHaveBeenCalledExactlyOnceWith({
      environmentId, input: { botId: member.botId, expectedPoolOwner: expectedOwner(owner),
        defaultModelSelection: { ...selection, options } },
    });
  } finally { await close(); }
});

it.each([
  ["remote_unreachable", "hub is offline"],
  ["remote_outdated", "Update GOAT on hub"],
] as const)("keeps both menus disabled when the Hub's models are refused with %s", async (reason, message) => {
  const { header, ops, close } = await menus(status, reason);
  try {
    expect(header).toMatchObject({ disabled: true, label: message });
    expect(ops).toMatchObject({ canChange: false, title: message });
    expect(mocks.read).toHaveBeenCalledTimes(1);
    header?.selectSelection(selection);
    ops?.selectSelection(selection);
    expect(mocks.update).not.toHaveBeenCalled();
    expect(mocks.settings).not.toHaveBeenCalled();
  } finally { await close(); }
});

it("never relays through a secondary without remoteBots: no Hub route, no menu, nothing read or saved", async () => {
  const { header, ops, close } = await menus({ ...status, remoteBots: false });
  try {
    expect(header).toBeNull();
    expect(ops?.relay).toBeUndefined();
    expect(mocks.read).not.toHaveBeenCalled();
    header?.selectSelection(selection);
    expect(mocks.update).not.toHaveBeenCalled();
    expect(mocks.settings).not.toHaveBeenCalled();
  } finally { await close(); }
});

it("keeps directly paired Hub updates local", async () => {
  const { poolMain: _main, ...direct } = status;
  const { header, ops, close } = await menus({ ...direct, poolOwner: { ...owner, nodeId: environmentId } });
  try {
    expect(mocks.read).not.toHaveBeenCalled();
    for (const [menu, bot] of [[header, main], [ops, member]] as const) {
      await act(async () => menu?.select("codex:local"));
      expect(mocks.update).toHaveBeenLastCalledWith({
        environmentId, input: { botId: bot.botId, defaultModelSelection: { ...selection, model: "local" } },
      });
    }
  } finally { await close(); }
});

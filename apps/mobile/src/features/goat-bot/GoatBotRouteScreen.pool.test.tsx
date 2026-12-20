// The react project runs this route and its hooks through Metro's release compiler.
// Keep real query, retention, selection, preview and visit hooks. Only the host,
// native services and the child chat renderer are replaced.
import { RegistryContext } from "@effect/atom-react";
import { encodeRemoteMachineThreadId, type HostStatus } from "@goat2/client";
import { EnvironmentId, type BotProfile } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

import { GoatBotRouteScreen } from "./GoatBotRouteScreen";
import { connectionRefusedAtom, keptAtom } from "./keptPerComputerStore";
import { mobilePoolObserver, poolOwnerSnapshot } from "./mobilePoolOwner";

import { WorkspaceTabBody } from "../workspace/WorkspaceTabBody";
import { BotsTabScreen } from "../workspace/BotsTabScreen";
import { channelEnvironment } from "../../state/channels";

const select = vi.fn();
vi.mock("react-native", () => ({
  useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1, scale: 3 }),
  Text: "span", View: ({ children }: { children: ReactNode }) => <div>{children}</div>, Alert: {}, Platform: { OS: "ios" }, AppState: { currentState: "active" },
  ScrollView: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  Pressable: (p: { children: ReactNode; onPress: () => void; accessibilityLabel: string }) =>
    <button aria-label={p.accessibilityLabel} onClick={p.onPress}>{p.children}</button>,
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { isVisible: () => false, dismiss: vi.fn() },
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({ useSelectWorkspaceDetail: () => select }));
vi.mock("../workspace/WorkspaceTabHeader", () => ({
  WorkspaceTabHeader: () => null, WorkspaceTabHeaderButton: () => null, WorkspaceTabHeaderTitle: () => null,
}));
vi.mock("../workspace/WorkspaceMuseDock", () => ({ museDockBottomClearance: () => 110 }));
vi.mock("../workspace/deferredBotHomeParts", () => ({ BotsTabNewBotSheet: () => null }));
vi.mock("../workspace/WorkspaceBotGlyph", () => ({ WorkspaceBotGlyph: () => null }));
vi.mock("../fleet/fleetModel", () => ({ useFleetUiState: () => ({ selectedEnvironmentId: null }) }));
vi.mock("../fleet/MachinePill", () => ({ MachinePill: () => null }));
vi.mock("../fleet/useFleetMachines", () => ({ useFleetMachines: () => [{ status: "online", waitingCount: 0 }] }));
vi.mock("../showcase/mobilePreviewDemo", () => ({ useMobilePreviewDemoState: () => ({ enabled: false }) }));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({ AppText: ({ children }: { children: ReactNode }) => <span>{children}</span> }));
vi.mock("./MobileBotSvgChips", () => ({ MobileBotSvgIcon: () => null }));
vi.mock("./MobileBotProfileAvatar", () => ({ MobileBotProfileAvatar: () => null }));
vi.mock("./mobileBotPinned", () => ({ useMobileBotPinnedIds: () => null }));
vi.mock("./useMobileGoatBotFace", () => ({ useMobileGoatBotFace: () => ({ state: "idle" }) }));
vi.mock("../../state/use-visible-minute-clock", () => ({ useVisibleNowMinuteMs: () => 0 }));
vi.mock("../../state/use-visible-atom-value", () => ({ useAtomValueWhileVisible: () => ({ items: [] }) }));
vi.mock("../../state/workspace", () => ({ useWorkspaceState: () => ({ environments: [{ environmentId: "desk" }] }) }));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({}),
  useRoute: () => ({ key: "goat-bot" }),
  useNavigationState: <T,>(select: (state: { index: number; routes: ReadonlyArray<{ key: string; name: string }> }) => T) =>
    select({ index: 0, routes: [{ key: "goat-bot", name: "GoatBot" }] }),
}));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotPresentedSettingsOwner: () => null }));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useAppForeground: () => true,
}));
vi.mock("../../components/motion/PerceivedLatencySkeleton", () => ({
  PerceivedLatencySkeleton: () => null,
}));
vi.mock("./MobileBotTemplateRetry", () => ({ MobileBotTemplateRetry: () => null }));
vi.mock("./mobileGoatBotAlertRoute", () => ({ MobileGoatBotAlertTask: () => null }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  const settled = { status: Atom.make("live"), error: Atom.make(null) };
  return {
    decisionInbox: { itemsAtom: null },
    threadEnvironment: { visit: "visit", interruptTurn: "stop" },
    environmentThreadDetails: { statusAtom: () => settled.status, errorAtom: () => settled.error },
  };
});
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => visit }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../state/entities", () => ({ useThreadShell: () => shell, useBotRowShell: () => shell }));
vi.mock("../../state/use-thread-detail", () => ({
  useThreadVisibleTurnItems: ({ threadId }: { threadId: string | null }) => threadId ? items : [],
}));
vi.mock("./openAsksRead", () => ({ openAsks: () => idle }));
vi.mock("./useOfflineBotSummary", () => ({ useKeptBotSummary: () => null }));
vi.mock("@goat2/client-runtime/relay", async () => {
  const { Atom } = await import("effect/reactivity");
  return { managedRelaySessionAtom: Atom.make(null) };
});
vi.mock("../../state/preferences", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  return {
    mobilePreferencesAtom: Atom.make(AsyncResult.success({ homeMode: "bot", goatBotEnvironmentId: "desk" })),
    updateMobilePreferencesAtom: Atom.make(null),
  };
});
vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentCatalog: { catalogValueAtom: Atom.make({ entries: new Map([["desk", {}]]) }) } };
});
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  const desk = {
    environmentId: "desk",
    label: "Desktop",
    connection: { phase: "connected" },
    serverConfig: {
      environment: {
        label: "Desktop",
        capabilities: { channelLedger: true, goatBotProfiles: true, goatBotMembers: true },
      },
      settings: {},
    },
  };
  const presentations = new Map([["desk", desk]]);
  return {
    environmentPresentations: { presentationsAtom: Atom.make(presentations) },
    useEnvironmentPresentation: () => ({ presentation: desk }),
  };
});
vi.mock("../../state/environments", async () => {
  const { environmentPresentations } = await import("../../state/presentation");
  const { useAtomValue } = await import("@effect/atom-react");
  const { useMemo } = await import("react");
  return {
    useEnvironments() {
      const presentationById = useAtomValue(environmentPresentations.presentationsAtom);
      const environments = useMemo(() => [...presentationById.values()], [presentationById]);
      return { environments, presentationById };
    },
  };
});
vi.mock("../../state/channels", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const permission = Atom.make(true);
  const command = { permissionAtom: () => permission };
  // Like the RPC query family, each distinct input has its own stable response.
  const listings = Atom.family((key: string) => {
    const owner = JSON.parse(key).expectedPoolOwner;
    const generation = owner?.generation ?? "1";
    const bots = ["goat", "reviewer", "writer"].map((name) => ({
      botId: name + generation,
      purpose: "", role: name === "goat" ? "main" : "member",
      name,
      state: "active",
      environmentId: "desk",
      sessionThreadId: owner?.nodeId === "studio"
        ? encodeRemoteMachineThreadId("studio", name + "-chat-" + generation)
        : name + "-chat-" + generation,
    }));
    return Atom.make(generation === "9" ? AsyncResult.initial(true) : AsyncResult.success({ bots }));
  });
  return {
    channelEnvironment: {
      createBot: command, setBotHidden: command, updateBot: command,
      listBots: ({ input }: { input: object }) => listings(JSON.stringify(input)),
    },
  };
});
vi.mock("./GoatBotScreen", () => ({
  GoatBotScreen: ({ main, member }: { main: BotProfile | null; member: BotProfile | null }) =>
    <div>{(member ?? main)?.sessionThreadId}</div>,
}));

const visit = vi.fn();
const idle = Atom.make(AsyncResult.initial());
const at = DateTime.makeUnsafe("2026-12-14T12:00:00Z");
const items = [{
  position: 0, visibility: "local", sourceItemId: "reply",
  item: {
    id: "reply", messageId: "msg", type: "assistant_message", text: "Live reply",
    streaming: false, status: "completed", startedAt: at, completedAt: at, updatedAt: at,
  },
}];
const shell = { lastVisitedAt: null };
const env = EnvironmentId.make("desk");
const healthy: HostStatus = {
  type: "host_status",
  subId: "status",
  pressure: { level: "ok", since: "now", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
  disk: { level: "ok", since: "now", availableBytes: 100, totalBytes: 200 },
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

function frame(generation: string, nodeId = "desk"): HostStatus {
  return {
    ...healthy,
    remoteBots: true,
    ...(nodeId === env ? {} : { poolMain: { nodeId, botId: "goat" + generation } }),
    poolOwner: {
      v: 1,
      clusterId: "fleet",
      nodeId,
      generation,
      rosterRevision: "1",
      phase: "ready",
      roster: { "origin/goat": "goat" + generation, "origin/reviewer": "reviewer" + generation, "origin/writer": "writer" + generation },
    },
  };
}

function mountRoute(status: HostStatus, botId?: string) {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  visit.mockClear();
  const registry = AtomRegistry.make();
  const writes = vi.fn();
  const stop = registry.subscribe(keptAtom("bots", env), writes);
  const host = document.createElement("div");
  const root = createRoot(host);
  const source = mobilePoolObserver(env);
  source.hello(env);
  source.apply();
  source.status(status);
  const props = {
    route: { params: { botId, rosterEnvironmentId: env } },
  } as unknown as Parameters<typeof GoatBotRouteScreen>[0];
  const show = () => act(async () => root.render(
    <RegistryContext.Provider value={registry}>
      <GoatBotRouteScreen {...props} />
    </RegistryContext.Provider>,
  ));
  const unmount = async () => {
    await act(async () => root.unmount());
    stop();
    source.close();
    registry.dispose();
  };
  return { host, show, source, writes, registry, unmount };
}

it.each([
  { name: "goat", botId: undefined },
  { name: "reviewer", botId: "reviewer1" },
])("settles the live $name route through direct and secondary owner changes", async ({ name, botId }) => {
  const { host, show, source, writes, unmount } = mountRoute(frame("1"), botId);
  try {
    await show();
    expect(host.textContent).toBe(name + "-chat-1");
    expect(visit).toHaveBeenCalledWith(expect.objectContaining({
      environmentId: env, input: expect.objectContaining({ threadId: name + "-chat-1" }),
    }));
    const snapshot = poolOwnerSnapshot();
    await act(async () => source.status(frame("1")));
    await show();
    expect(poolOwnerSnapshot()).toBe(snapshot);
    expect(visit).toHaveBeenCalledTimes(1);
    expect(host.textContent).toBe(name + "-chat-1");
    await act(async () => source.status(frame("2", "studio")));
    expect(host.textContent).toBe(encodeRemoteMachineThreadId("studio", name + "-chat-2"));
    await act(async () => source.status(frame("3")));
    expect(host.textContent).toBe(name + "-chat-3");
    await act(async () => source.close());
    expect(host.textContent).not.toContain("-chat-");
    expect(writes).not.toHaveBeenCalled();
  } finally {
    await unmount();
  }
});

it("keeps the ordinary roster once when the paired host has no Pool", async () => {
  const { host, show, writes, unmount } = mountRoute(healthy);
  try {
    await show();
    await show();
    expect(host.textContent).toBe("goat-chat-1");
    expect(writes).toHaveBeenCalledTimes(1);
  } finally {
    await unmount();
  }
});

it("shows a refused member's computer while its Pool route is unavailable", async () => {
  const { host, show, registry, unmount } = mountRoute(frame("1"), "reviewer1");
  try {
    await show();
    expect(host.textContent).toBe("reviewer-chat-1");
    await act(async () => registry.set(connectionRefusedAtom(env), true));
    expect(host.textContent).toBe("GOAT on Desktop did not accept this device");
  } finally {
    await unmount();
  }
});

it("publishes all three real buttons at roster readiness without a frame barrier and removes them on refusal", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const frames: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => frames.push(cb));
  const source = mobilePoolObserver(env);
  source.hello(env);
  source.apply();
  const registry = AtomRegistry.make();
  const host = document.createElement("div");
  const root = createRoot(host);
  const open = () => [...host.querySelectorAll<HTMLButtonElement>('button[aria-label^="Open "]')];
  const owner = { clusterId: "fleet", generation: "9", rosterRevision: "1", nodeId: "desk" };
  const response = channelEnvironment.listBots({
    environmentId: env, input: { includeDeleted: true, expectedPoolOwner: owner },
  }) as Atom.Writable<unknown>;
  try {
    await act(async () => root.render(
      <RegistryContext.Provider value={registry}>
        <WorkspaceTabBody tab="bots" onOpenAccountMenu={() => {}}>
          <BotsTabScreen onOpenAccountMenu={() => {}} />
        </WorkspaceTabBody>
      </RegistryContext.Provider>,
    ));
    expect(host.textContent).not.toContain("reviewer");
    expect(host.textContent).toContain("Syncing your bots and recent activity.");
    await act(async () => source.status(frame("9")));
    expect(host.textContent).not.toContain("reviewer");
    const bots = ["goat", "reviewer", "writer"].map((name) => ({
      botId: name + "9", name, purpose: "", state: "active", role: name === "goat" ? "main" : "member",
      environmentId: env, sessionThreadId: name + "-chat-9",
    }));
    await act(async () => registry.set(response, AsyncResult.success({ bots })));
    expect(open().map((row) => row.textContent)).toEqual(["goat", "reviewer", "writer"]);
    expect(frames).toHaveLength(0);
    expect(host.textContent).not.toContain("Syncing your bots");
    for (const row of open()) act(() => row.click());
    expect(select.mock.calls.map(([detail]) => detail.params.botId)).toEqual([undefined, "reviewer9", "writer9"]);
    await act(async () => registry.set(connectionRefusedAtom(env), true));
    expect(host.textContent).not.toContain("reviewer");
    expect(host.textContent).not.toContain("writer");
  } finally {
    await act(async () => root.unmount());
    source.close();
    registry.dispose();
    vi.unstubAllGlobals();
  }
});

it("can recover a deep-linked member from a partial answer without opening main", async () => {
  const { host, registry, show, unmount } = mountRoute(frame("9"), "writer9");
  const owner = { clusterId: "fleet", generation: "9", rosterRevision: "1", nodeId: "desk" };
  const response = channelEnvironment.listBots({
    environmentId: env, input: { includeDeleted: true, expectedPoolOwner: owner },
  }) as Atom.Writable<unknown>;
  const bots = ["goat", "reviewer", "writer"].map((name) => ({
    botId: name + "9", name, purpose: "", state: "active", role: name === "goat" ? "main" : "member",
    environmentId: env, sessionThreadId: name + "-chat-9",
  }));
  try {
    await show();
    await act(async () => registry.set(response, AsyncResult.success({ bots: bots.slice(0, 1) })));
    expect(visit).not.toHaveBeenCalled();
    const retry = host.querySelector<HTMLButtonElement>('button[aria-label="Try again"]');
    expect(retry).not.toBeNull();
    const refresh = vi.spyOn(registry, "refresh");
    act(() => retry?.click());
    expect(refresh).toHaveBeenCalledWith(response);
    await act(async () => registry.set(response, AsyncResult.success({ bots })));
    expect(host.textContent).toBe("writer-chat-9");
    expect(visit).toHaveBeenCalledTimes(1);
  } finally {
    await unmount();
  }
});

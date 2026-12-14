// The react project runs this route and its hooks through Metro's release compiler.
// Keep real query, retention, selection, preview and visit hooks. Only the host,
// native services and the child chat renderer are replaced.
import { RegistryContext } from "@effect/atom-react";
import { encodeRemoteMachineThreadId, type HostStatus } from "@goat2/client";
import { EnvironmentId, type BotProfile } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

import { GoatBotRouteScreen } from "./GoatBotRouteScreen";
import { connectionRefusedAtom, keptAtom } from "./keptPerComputerStore";
import { mobilePoolObserver, poolOwnerSnapshot } from "./mobilePoolOwner";

vi.mock("react-native", () => ({ Text: "span", View: "div", Alert: {} }));
vi.mock("@react-navigation/native", () => ({ useIsFocused: () => true }));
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
vi.mock("../../state/threads", () => ({ threadEnvironment: { visit: "visit", interruptTurn: "stop" } }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => visit }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../state/entities", () => ({ useThreadShell: () => shell }));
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
    const bots = ["goat", "reviewer"].map((name) => ({
      botId: name + generation,
      role: name === "goat" ? "main" : "member",
      name,
      state: "active",
      environmentId: "desk",
      sessionThreadId: owner?.nodeId === "studio"
        ? encodeRemoteMachineThreadId("studio", name + "-chat-" + generation)
        : name + "-chat-" + generation,
    }));
    return Atom.make(AsyncResult.success({ bots }));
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
      roster: { "origin/goat": "goat" + generation, "origin/reviewer": "reviewer" + generation },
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

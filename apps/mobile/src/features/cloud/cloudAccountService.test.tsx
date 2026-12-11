import { act } from "react";
import { createRoot } from "react-dom/client";
import { RegistryContext } from "@effect/atom-react";
import {
  BearerConnectionProfile,
  BearerConnectionTarget,
  RelayConnectionTarget,
} from "@goat2/client-runtime/connection";
import {
  EnvironmentId,
  MessageId,
  type OrchestrationV2ProjectedTurnItem,
  ThreadId,
  TurnItemId,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";

// Signing out touches the relay, notifications and drafts; only what it does to kept answers is under test.
vi.mock("@goat2/client-runtime/relay", () => ({
  createCloudAccountService: () => ({}),
  invalidateManagedRelaySessionToken: vi.fn(),
  managedRelaySessionAtom: {},
  readmitConnectKey: vi.fn(),
  ManagedRelay: {},
  setManagedRelaySession: vi.fn(),
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  reportAtomCommandResult: vi.fn(),
  runAtomCommand: vi.fn(),
  settleAsyncResult: vi.fn(),
  squashAtomCommandFailure: vi.fn(),
}));
vi.mock("../../lib/runtime", () => ({ runtime: {} }));
vi.mock("../../state/use-composer-drafts", () => ({
  getComposerCloudAccountId: vi.fn(),
  restoreCloudComposerDrafts: vi.fn(),
}));
vi.mock("../agent-awareness/remoteRegistration", () => ({
  releaseAgentAwarenessRelayTokenProvider: vi.fn(),
  setAgentAwarenessRelayTokenProvider: vi.fn(),
  unregisterAgentAwarenessDeviceForCurrentUser: vi.fn(),
}));
vi.mock("./cloud-drafts", () => ({ removeCloudEnvironments: {} }));
vi.mock("./connectOnboarding", () => ({
  clearConnectOnboardingRequest: vi.fn(),
  requestConnectOnboarding: vi.fn(),
}));
vi.mock("./publicConfig", () => ({ resolveRelayClerkTokenOptions: vi.fn() }));
vi.mock("../../state/atom-registry", async () => {
  const { AtomRegistry } = await import("effect/reactivity");
  return { appAtomRegistry: AtomRegistry.make() };
});
vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      catalogValueAtom: Atom.make<unknown>({ isReady: true, entries: new Map() }),
    },
  };
});
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentPresentations: { presentationsAtom: Atom.make(new Map()) } };
});
vi.mock("../../state/channels", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const idle = Atom.make(AsyncResult.initial());
  return { channelEnvironment: { listBots: () => idle } };
});
// Needs you's open asks read, refreshed when a computer refuses or leaves; idle here.
vi.mock("../goat-bot/openAsksRead", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const idle = Atom.make(AsyncResult.initial());
  return { openAsks: () => idle };
});
// Each computer's main bot conversation, as the phone holds it.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
const conversation = vi.hoisted(() => ({ items: [] as unknown[] }));
vi.mock("../../state/use-thread-detail", () => ({
  useThreadVisibleTurnItems: () => conversation.items,
}));

import { environmentCatalog } from "../../connection/catalog";
import { appAtomRegistry } from "../../state/atom-registry";
import { installKeptSummaryPersistence } from "../goat-bot/keptPerComputerStore";
import { createKeptSummaryStore } from "../goat-bot/keptSummaryStore";
import { followKeptPerComputerCatalog, useKeptPerComputer } from "../goat-bot/useKeptPerComputer";
import { useMobileBotPreview } from "../goat-bot/useMobileBotPreview";
import { deactivateCloudRelayAccount } from "./cloudAccountService";

const RELAY_ONLY = EnvironmentId.make("relay-only");
const ALSO_LAN = EnvironmentId.make("also-lan");
const relayRoute = (environmentId: EnvironmentId) => ({
  target: new RelayConnectionTarget({ environmentId, label: "Desk" }),
  profile: Option.none(),
});
const catalog = {
  isReady: true,
  entries: new Map<EnvironmentId, object>([
    [RELAY_ONLY, relayRoute(RELAY_ONLY)],
    [
      ALSO_LAN,
      {
        target: new BearerConnectionTarget({
          environmentId: ALSO_LAN,
          label: "Studio",
          connectionId: "lan",
        }),
        profile: Option.some(
          new BearerConnectionProfile({
            connectionId: "lan",
            environmentId: ALSO_LAN,
            label: "Studio",
            httpBaseUrl: "http://192.168.1.10:3773/",
            wsBaseUrl: "ws://192.168.1.10:3773/",
          }),
        ),
        alternateRoutes: [relayRoute(ALSO_LAN)],
      },
    ],
  ]),
};

const threadId = ThreadId.make("thread-bot");
const time = DateTime.makeUnsafe("2026-10-12T12:00:00Z");
const reply: OrchestrationV2ProjectedTurnItem = {
  position: 0,
  visibility: "local",
  sourceThreadId: threadId,
  sourceItemId: TurnItemId.make("b1"),
  item: {
    id: TurnItemId.make("b1"),
    threadId,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "completed",
    title: null,
    startedAt: time,
    completedAt: time,
    updatedAt: time,
    messageId: MessageId.make("m-b1"),
    text: "The build is waiting on you.",
    type: "assistant_message",
    streaming: false,
  },
};

it("signing out drops the saved summaries and hides the relay-only computer at once", async () => {
  conversation.items = [reply];
  const registry = appAtomRegistry;
  const saved = new Map<string, string>();
  const store = createKeptSummaryStore({
    read: async (id, kind) => saved.get(JSON.stringify([id, kind])) ?? null,
    write: async (id, kind, value) => {
      saved.set(JSON.stringify([id, kind]), value);
    },
    remove: async (id, kind) => {
      saved.delete(JSON.stringify([id, kind]));
    },
    markPurge: async () => {
      saved.clear();
    },
    deleteSummaries: async () => {
      saved.clear();
    },
    sweep: async () => {},
  });
  for (const id of [RELAY_ONLY, ALSO_LAN])
    await store.keep(store.lease(id), "asks", "paired", 1, {
      asks: [],
      total: 0,
      truncated: false,
    });
  using _persistence = {
    [Symbol.dispose]: installKeptSummaryPersistence(registry, {
      store,
      accountAtom: Atom.make<string | null>("signed-in"),
      scopes: async () => ["paired"],
    }),
  };
  const stop = followKeptPerComputerCatalog(registry);
  registry.set(environmentCatalog.catalogValueAtom as unknown as Atom.Writable<unknown>, catalog);
  const seen = new Map<EnvironmentId, { line: string | null; bots: unknown }>();
  const bots = { bots: [{ botId: "main" }] };
  function Computer(props: { readonly environmentId: EnvironmentId; readonly online: boolean }) {
    const data = props.online ? bots : null;
    const kept = useKeptPerComputer(
      "bots",
      props.environmentId,
      {
        data,
        successResult: null,
        cause: null,
        error: null,
        isPending: false,
        isSuccess: data !== null,
        refresh: () => {},
      },
      !props.online,
    );
    const line = useMobileBotPreview({ environmentId: props.environmentId, threadId })?.text;
    seen.set(props.environmentId, { line: line ?? null, bots: kept });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  const show = (online: boolean) =>
    act(async () =>
      root.render(
        <RegistryContext value={registry}>
          <Computer environmentId={RELAY_ONLY} online={online} />
          <Computer environmentId={ALSO_LAN} online={online} />
        </RegistryContext>,
      ),
    );
  await show(true);
  // The relay dropped with the account; both computers show what was kept.
  await show(false);
  expect(seen.get(RELAY_ONLY)).toEqual({ line: "The build is waiting on you.", bots });
  expect(seen.get(ALSO_LAN)).toEqual({ line: "The build is waiting on you.", bots });
  await act(async () => deactivateCloudRelayAccount());
  expect(seen.get(RELAY_ONLY)).toEqual({ line: null, bots: null });
  expect(seen.get(ALSO_LAN)).toEqual({ line: "The build is waiting on you.", bots });
  expect(saved.size).toBe(0);
  await act(async () => root.unmount());
  stop();
});

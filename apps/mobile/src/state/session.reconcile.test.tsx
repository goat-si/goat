import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type {
  EnvironmentRegistry as EnvironmentRegistryNs,
  EnvironmentSupervisor as EnvironmentSupervisorNs,
  Goat2PenConnectionTarget,
  PreparedConnection,
} from "@goat2/client-runtime/connection";
import type { RpcSession } from "@goat2/client-runtime/rpc/session";
import {
  AuthDiagnosticsReadScope,
  AuthFilesystemReadScope,
  AuthFilesystemWriteScope,
  AuthMemoryReadScope,
  AuthMemoryWriteScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthSettingsWriteScope,
  AuthSourceControlWriteScope,
  AuthTerminalOperateScope,
  AuthTerminalReadScope,
  EnvironmentId,
  ProjectId,
  ThreadId,
  type ThreadPullRequestLink,
  authScopeResponse,
  type AuthSessionState,
} from "@goat2/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import type { AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  penTarget: null as Goat2PenConnectionTarget | null,
  registry: null as AtomRegistry.AtomRegistry | null,
  transportRef: null as SubscriptionRef.SubscriptionRef<Option.Option<RpcSession>> | null,
}));

vi.mock("./atom-registry", async () => {
  const { AtomRegistry: AR } = await import("effect/reactivity");
  harness.registry = AR.make();
  return { appAtomRegistry: harness.registry };
});

vi.mock("../connection/runtime", async () => {
  const Clock = await import("effect/Clock");
  const EffectMod = await import("effect/Effect");
  const LayerMod = await import("effect/Layer");
  const OptionMod = await import("effect/Option");
  const StreamMod = await import("effect/Stream");
  const SubscriptionRefMod = await import("effect/SubscriptionRef");
  const { Atom: AtomMod } = await import("effect/reactivity");
  const { EnvironmentId: EnvId } = await import("@goat2/contracts");
  const {
    AVAILABLE_CONNECTION_STATE,
    EnvironmentRegistry,
    EnvironmentSupervisor,
    Goat2PenConnectionTarget: PenTargetCtor,
  } = await import("@goat2/client-runtime/connection");

  const penTarget = new PenTargetCtor({
    environmentId: EnvId.make("pen-mobile-hook-1"),
    label: "Mac Studio",
    connectionId: "pen-mobile-1",
    nodeId: "node-mobile-1",
    noisePub: "pub-mobile-1",
    relays: [],
    phoneKeyRef: "phone-key-mobile-1",
  });
  const penPrepared: PreparedConnection = {
    environmentId: penTarget.environmentId,
    label: penTarget.label,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
    target: penTarget,
  };
  const { transportRef, preparedRef, stateRef, clock } = EffectMod.runSync(
    EffectMod.gen(function* () {
      const transportRef = yield* SubscriptionRefMod.make(OptionMod.none<RpcSession>());
      const preparedRef = yield* SubscriptionRefMod.make(OptionMod.some(penPrepared));
      const stateRef = yield* SubscriptionRefMod.make(AVAILABLE_CONNECTION_STATE);
      const clock = yield* Clock.Clock;
      return { transportRef, preparedRef, stateRef, clock };
    }),
  );
  harness.penTarget = penTarget;
  harness.transportRef = transportRef;

  const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
    target: penTarget,
    state: stateRef,
    session: transportRef,
    prepared: preparedRef,
    connect: EffectMod.void,
    disconnect: EffectMod.void,
    retryNow: EffectMod.void,
  } satisfies EnvironmentSupervisorNs.EnvironmentSupervisor["Service"]);

  const followStream: EnvironmentRegistryNs.EnvironmentRegistry["Service"]["followStream"] = <
    A,
    E,
    R,
  >(
    _environmentId: EnvironmentId,
    stream: Stream.Stream<A, E, R>,
  ) => StreamMod.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor);

  const layer = LayerMod.mergeAll(
    LayerMod.succeed(
      EnvironmentRegistry.EnvironmentRegistry,
      EnvironmentRegistry.EnvironmentRegistry.of({
        followStream,
      } as unknown as EnvironmentRegistryNs.EnvironmentRegistry["Service"]),
    ),
    LayerMod.succeed(Clock.Clock, clock),
  );
  return { connectionAtomRuntime: AtomMod.runtime(layer) };
});

vi.mock("expo-clipboard", () => ({ setStringAsync: vi.fn(async () => {}) }));
vi.mock("../components/ui/Dialog", () => ({ alert: vi.fn(), confirm: vi.fn(async () => true) }));
vi.mock("../lib/openExternalUrl", () => ({ tryOpenExternalUrl: vi.fn(async () => true) }));
vi.mock("./threads", () => ({
  threadEnvironment: {
    linkPullRequest: {},
    unlinkPullRequest: {},
    watchPullRequest: {},
  },
}));
vi.mock("./use-atom-command", () => ({
  useAtomCommand: () => vi.fn(async () => ({ _tag: "Success" as const, value: {} })),
}));

import { channelEnvironment } from "./channels";
import { serverEnvironment } from "./server";
import { useEnvironmentIsGoat2Pen, useEnvironmentScope, useEnvironmentScopeDenied } from "./session";
import { vcsEnvironment } from "./vcs";
import { useLinkedPullRequestActions } from "../features/threads/useLinkedPullRequestActions";

const BASE_SESSION = {
  authenticated: true,
  auth: {
    policy: "loopback-browser",
    bootstrapMethods: ["one-time-token"],
    sessionMethods: ["browser-session-cookie", "bearer-access-token"],
    sessionCookieName: "goat-session",
  },
} satisfies Omit<AuthSessionState, "scopes" | "permissions">;

const OWNER_PHONE_SCOPES = [
  AuthOrchestrationReadScope,
  AuthOrchestrationOperateScope,
  AuthDiagnosticsReadScope,
  AuthFilesystemReadScope,
  AuthFilesystemWriteScope,
  AuthTerminalReadScope,
  AuthTerminalOperateScope,
  AuthSourceControlWriteScope,
  AuthMemoryReadScope,
  AuthMemoryWriteScope,
  AuthSettingsWriteScope,
] as const;

const OWNER_SESSION_STATE = {
  ...BASE_SESSION,
  ...authScopeResponse(OWNER_PHONE_SCOPES),
} satisfies AuthSessionState;

const NARROWED_SESSION_STATE = {
  ...BASE_SESSION,
  ...authScopeResponse([AuthOrchestrationReadScope]),
} satisfies AuthSessionState;

const dummySession = (sessionState: Effect.Effect<AuthSessionState>): RpcSession =>
  ({
    sessionState,
  }) as unknown as RpcSession;

interface ObservedPresentation {
  readonly isPen: boolean;
  readonly canOperate: boolean;
  readonly operateDenied: boolean;
  readonly canWriteSettings: boolean;
  readonly canLinkPr: boolean;
  readonly canUnlinkPrMenu: boolean;
  readonly canUpdateSettingsRpc: boolean;
  readonly canRunStorageCleanupRpc: boolean;
  readonly canRotateWebhookTokenRpc: boolean;
  readonly canRotateWebhookSecretRpc: boolean;
  readonly canPrepareAcpRpc: boolean;
  readonly canCreateBranchRefRpc: boolean;
  readonly canRemoveWorktreeRpc: boolean;
  readonly canToggleScheduledTaskRpc: boolean;
  readonly canArchiveBotRpc: boolean;
}

const dummyRuntime = {
  serverConfig: {
    environment: {
      capabilities: {
        threadPullRequests: true,
        threadPullRequestWatch: true,
      },
    },
  },
} as unknown as Parameters<typeof useLinkedPullRequestActions>[0]["runtime"];

function HookProbe({
  environmentId,
  onReport,
}: {
  readonly environmentId: EnvironmentId;
  readonly onReport: (next: ObservedPresentation) => void;
}) {
  const dummyThread = {
    id: ThreadId.make("thread-1"),
    environmentId,
    projectId: ProjectId.make("project-1"),
  } as unknown as Parameters<typeof useLinkedPullRequestActions>[0]["thread"];

  const isPen = useEnvironmentIsGoat2Pen(environmentId);
  const canOperate = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  const operateDenied = useEnvironmentScopeDenied(environmentId, AuthOrchestrationOperateScope);
  const canWriteSettings = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const linkedPrActions = useLinkedPullRequestActions({
    thread: dummyThread,
    project: null,
    runtime: dummyRuntime,
  });
  const canUnlinkPrMenu = linkedPrActions
    .menuActions({
      host: "github.com",
      repository: "owner/repo",
      number: 42,
      url: "https://github.com/owner/repo/pull/42",
      source: "manual",
      snapshot: null,
    } as ThreadPullRequestLink)
    .some((action) => action.id === "unlink");
  const canUpdateSettingsRpc = useAtomValue(
    serverEnvironment.updateSettings.permissionAtom(environmentId),
  );
  const canRunStorageCleanupRpc = useAtomValue(
    serverEnvironment.runStorageCleanup.permissionAtom(environmentId),
  );
  const canRotateWebhookTokenRpc = useAtomValue(
    serverEnvironment.rotateScheduledTaskWebhookToken.permissionAtom(environmentId),
  );
  const canRotateWebhookSecretRpc = useAtomValue(
    serverEnvironment.rotateScheduledTaskWebhookSecret.permissionAtom(environmentId),
  );
  const canPrepareAcpRpc = useAtomValue(
    serverEnvironment.prepareAcpRegistryAgent.permissionAtom(environmentId),
  );
  const canCreateBranchRefRpc = useAtomValue(vcsEnvironment.createRef.permissionAtom(environmentId));
  const canRemoveWorktreeRpc = useAtomValue(
    vcsEnvironment.removeWorktree.permissionAtom(environmentId),
  );
  const canToggleScheduledTaskRpc = useAtomValue(
    serverEnvironment.setScheduledTaskEnabled.permissionAtom(environmentId),
  );
  const canArchiveBotRpc = useAtomValue(channelEnvironment.deleteBot.permissionAtom(environmentId));

  onReport({
    isPen,
    canOperate,
    operateDenied,
    canWriteSettings,
    canLinkPr: linkedPrActions.canLink,
    canUnlinkPrMenu,
    canUpdateSettingsRpc,
    canRunStorageCleanupRpc,
    canRotateWebhookTokenRpc,
    canRotateWebhookSecretRpc,
    canPrepareAcpRpc,
    canCreateBranchRefRpc,
    canRemoveWorktreeRpc,
    canToggleScheduledTaskRpc,
    canArchiveBotRpc,
  });
  return null;
}

const cleanups: Array<() => void> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) {
    cleanup();
  }
  await Effect.runPromise(SubscriptionRef.set(harness.transportRef!, Option.none()));
});

it("marks cached grants stale on disconnect without showing denied, blocks stale flash during pending reconnect, and hides local-only controls despite owner scopes", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
  });

  let latest: ObservedPresentation | null = null;
  await act(async () => {
    root.render(
      <RegistryContext value={harness.registry!}>
        <HookProbe
          environmentId={harness.penTarget!.environmentId}
          onReport={(next) => {
            latest = next;
          }}
        />
      </RegistryContext>,
    );
  });

  // 1. Connect s1 with full owner phone scopes: allowed actions activate, local-only host actions stay hidden.
  await act(async () => {
    await Effect.runPromise(
      SubscriptionRef.set(
        harness.transportRef!,
        Option.some(dummySession(Effect.succeed(OWNER_SESSION_STATE))),
      ),
    );
    await new Promise((resolve) => setTimeout(resolve, 25));
  });

  expect(latest).toEqual({
    isPen: true,
    canOperate: true,
    operateDenied: false,
    canWriteSettings: true,
    canLinkPr: false,
    canUnlinkPrMenu: false,
    canUpdateSettingsRpc: false,
    canRunStorageCleanupRpc: false,
    // URL token rotation stays at the desktop (W1-A); owner phones with settings:write rotate a
    // signed routine's signing secret (W2-B09).
    canRotateWebhookTokenRpc: false,
    canRotateWebhookSecretRpc: true,
    canPrepareAcpRpc: false,
    canCreateBranchRefRpc: true,
    canRemoveWorktreeRpc: true,
    canToggleScheduledTaskRpc: true,
    canArchiveBotRpc: true,
  });

  // 2. Disconnect: gated controls immediately disable/hide, WITHOUT falsely reporting "denied".
  await act(async () => {
    await Effect.runPromise(SubscriptionRef.set(harness.transportRef!, Option.none()));
    await new Promise((resolve) => setTimeout(resolve, 25));
  });

  expect(latest).toMatchObject({
    canOperate: false,
    operateDenied: false,
    canWriteSettings: false,
    canRemoveWorktreeRpc: false,
    canToggleScheduledTaskRpc: false,
    canArchiveBotRpc: false,
    canLinkPr: false,
  });

  // 3. Reconnect s2 before `phone_hello` resolves: must NOT flash s1's stale cached grants.
  const nextHello = await Effect.runPromise(Deferred.make<AuthSessionState>());
  await act(async () => {
    await Effect.runPromise(
      SubscriptionRef.set(
        harness.transportRef!,
        Option.some(dummySession(Deferred.await(nextHello))),
      ),
    );
    await new Promise((resolve) => setTimeout(resolve, 25));
  });

  expect(latest).toMatchObject({
    canOperate: false,
    operateDenied: false,
    canWriteSettings: false,
    canRemoveWorktreeRpc: false,
    canToggleScheduledTaskRpc: false,
    canArchiveBotRpc: false,
    canLinkPr: false,
  });

  // 4. Host answers `phone_hello` with narrowed scopes: UI transitions cleanly to host-denied.
  await act(async () => {
    await Effect.runPromise(Deferred.succeed(nextHello, NARROWED_SESSION_STATE));
    await new Promise((resolve) => setTimeout(resolve, 25));
  });

  expect(latest).toMatchObject({
    canOperate: false,
    operateDenied: true,
    canWriteSettings: false,
    canRemoveWorktreeRpc: false,
    canToggleScheduledTaskRpc: false,
    canArchiveBotRpc: false,
    canLinkPr: false,
  });
});

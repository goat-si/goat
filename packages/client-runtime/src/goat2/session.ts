import { registerGitPullCapability, setGitPullCapability, clearGitPullCapability } from "@goat2/client/git-pull-capability";
import { machineInterestSinkFromTransport } from "@goat2/client";
import {
  clearRemotePanelCapability,
  clearRemoteSideChatForkCapability,
  clearRemoteThreadCommandsCapability,
  setRemotePanelCapability,
  setRemoteSideChatForkCapability,
  setRemoteThreadCommandsCapability,
} from "@goat2/client/remote-capabilities";
import { clearPoolBrainStatus, setPoolBrainStatus } from "@goat2/client/pool-brain";
import {
  AuthDiagnosticsReadScope,
  AuthEnvironmentScope,
  AuthFilesystemReadScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthSessionState,
  authScopeResponse,
  ComputerUseApp,
  CuaHostStatus,
  EnvironmentId,
  GLOBAL_SKILLS_WS_METHODS,
  GitPreparePullRequestThreadInput,
  GlobalSkillsRpcError,
  MESSAGE_NAMED_BUILTIN_SKILLS,
  ModelFavorite,
  PROVIDER_SEND_TURN_MAX_FILE_BYTES,
  ServerConfig,
  ServerProviderSkill,
  ServerSettings,
  WS_METHODS,
  type ServerConfigStreamProviderStatusesEvent,
  type ServerConfigStreamSettingsUpdatedEvent,
  type ServerProvider,
} from "@goat2/contracts";
import type {
  BoardSubscription,
  BoardUpdate,
  BoardWsAction,
  ComputerUsePermissions,
  ComputerUsePlatform,
  DesktopAppsUnavailableReason,
  HostSettings,
  MachineInterest,
  MachineRef,
  MemoryFileDocument,
  MemoryFileEntry,
  MemoryScope,
  MemorySearchResult,
  MemoryStatusSnapshot,
} from "@goat2/contracts-rs";
import * as Duration from "effect/Duration";
import * as Cause from "effect/Cause";
import * as Queue from "effect/Queue";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as RpcSchema from "effect/rpc/RpcSchema";
import * as Socket from "effect/socket/Socket";
import * as RpcClientError from "effect/rpc/RpcClientError";
import { WsRpcGroup, type WsRpcProtocolClient } from "../rpc/protocol.ts";
import type { RpcSession } from "../rpc/session.ts";
import { environmentMismatchError } from "../connection/errors.ts";
import {
  ConnectionBlockedError,
  ConnectionTransientError,
  type PreparedConnection,
} from "../connection/model.ts";
import { goat2BotPreview, goat2HubRoster, registerGoat2BotMethods } from "./botMethods.ts";
import { registerGoat2BotChannelMethods } from "./botChannelMethods.ts";
import { registerGoat2BotModelPolicyMethods } from "./botModelPolicyMethods.ts";
import { registerGoat2PoolBrainMethods } from "./poolBrainMethods.ts";
import { readGoat2ComputerUseHistory } from "./computerUseHistoryMethod.ts";
import { bindGoat2DeviceHttpContext, registerGoat2DeviceMethods } from "./deviceMethods.ts";
import { registerGoat2GitMethods } from "./gitMethods.ts";
import { beginGitTextGeneration, clearGitTextGeneration, setGitTextGeneration } from "@goat2/client/git-text-generation";
import { registerGoat2HandoffMethods } from "./handoffMethods.ts";
import { registerGoat2LiveViewMethods } from "./liveViewMethods.ts";
import { registerGoat2MediaMethods } from "./mediaMethods.ts";
import { registerGoat2McpAppMethods } from "./mcpAppMethods.ts";
import { registerGoat2MemoryMethods, registerGoat2SessionMethods } from "./memoryMethods.ts";
import { registerGoat2AppearanceMethods } from "./appearanceMethods.ts";
import { registerGoat2PrMethods } from "./prMethods.ts";
import { registerGoat2PrReadMethods } from "./prMethods.reads.ts";
import { prepareGoat2PullRequestThread } from "./prCheckout.ts";
import { registerGoat2PrWriteMethods } from "./prMethods.writes.ts";
import { registerGoat2ProjectMethods } from "./projectMethods.ts";
import { registerGoat2RemoteLiveAccessMethods } from "./remoteLiveAccessMethods.ts";
import { registerGoat2ScheduledTaskMethods } from "./scheduledTasksMethods.ts";
import { registerGoat2SlackChannelMethods } from "./slackChannelMethods.ts";
import { registerGoat2UnifiedBotChannelMethods } from "./unifiedBotChannelMethods.ts";
import { registerGoat2UnifiedBotApiMethods } from "./unifiedBotChannelMethods.ts";
import {
  executionSettingsFromFrame,
  GOAT2_PHONE_CAPABILITY_MODEL_FAVORITES,
  registerGoat2NotificationsMethods,
  updateGoat2ModelFavorites,
} from "./notificationsMethods.ts";
import { registerGoat2Methods } from "./shellMethod.ts";
import { subscribeGoat2ProviderUpdates } from "./providersConfig.ts";
import { registerGoat2SearchMethods } from "./searchMethods.ts";
import { registerGoat2HistorySearchMethods } from "./historySearchMethods.ts";
import { subscribeBrowserOwners } from "./browserOwners.ts";
import { registerGoat2TerminalMethods } from "./terminalMethods.ts";
import { registerGoat2UsageMethods } from "./usageMethods.ts";
import { registerGoat2WorkspaceMethods } from "./workspaceMethods.ts";
import { Goat2MachineIdentity } from "./machineIdentity.ts";
import { FleetInterestSession } from "@goat2/client/fleet-interest";
import {
  followGoat2Fleet,
  GOAT2_MACHINE_NEW_THREAD_OPTIONS_METHOD,
  readGoat2MachineNewThreadOptions,
  type Goat2MachineNewThreadOptionsInput,
} from "./fleetFeed.ts";
import { reconcileGoat2PhoneScopes } from "./phonePolicy.ts";
import { registerGoat2ServerUpdateMethods } from "./serverUpdateMethods.ts";
import { wireThread } from "./remoteThreadIdentity.ts";
import type { CommandBody, HostFrame } from "./frames.ts";
import {
  makeGoat2Wire,
  Goat2CommandError,
  Goat2SubscriptionError,
  Goat2WireError,
} from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

const PEN_OVER_CAP_CLOSE_CODE = 4430;
const PEN_OVER_CAP_ERROR_CODE = "ERR_PEN_OVER_CAP";
const PEN_OVER_CAP_BACKOFF_MS = 60_000;

interface Goat2PenSocketLike extends Socket.WebSocketLike {
  readonly peekReconnectDelayMs?: () => number | null;
  readonly getReconnectDelayMs?: () => number;
  readonly failure?: unknown;
  readonly isOverCap?: boolean;
}

const isOverCapMessage = (value: unknown): boolean =>
  typeof value === "string" &&
  (value === PEN_OVER_CAP_ERROR_CODE ||
    value.startsWith(`${PEN_OVER_CAP_ERROR_CODE}:`) ||
    value.includes(PEN_OVER_CAP_ERROR_CODE));

const isOverCapSocketFailure = (
  socket: Goat2PenSocketLike,
  error: { readonly code?: number; readonly reason?: string; readonly message?: string },
): boolean => {
  if (socket.isOverCap === true) return true;
  if (error.code === PEN_OVER_CAP_CLOSE_CODE) return true;
  if (isOverCapMessage(error.reason) || isOverCapMessage(error.message)) return true;
  const failure = socket.failure;
  if (typeof failure === "object" && failure !== null) {
    const code = (failure as { readonly code?: unknown }).code;
    if (code === PEN_OVER_CAP_ERROR_CODE) return true;
    const message = (failure as { readonly message?: unknown }).message;
    if (isOverCapMessage(message)) return true;
  }
  return false;
};

// Pen's 4401 (the native bridge's ERR_PEN_REFUSED at dial, apps/mobile/modules/goat-pen-rs) has two causes the phone
// cannot tell apart: the machine no longer lists this phone (removed or replaced there: pair again), or GOAT on it has no Pen
// registration right now (quit, crashed, updating or restarting its Pen run; Pen closes and refuses listed phones with
// 4401 until GOAT registers again, pen/internal/daemon/clients_test.go). GOAT 1 #3584: say both, keep rechecking slowly
// (the second cause ends on its own), and never park the phone in a state only re-pairing would leave.
const PEN_REFUSED_CLOSE_CODE = 4401;
const PEN_REFUSED_RECHECK_MS = 30_000;
const PEN_REFUSED_ERROR_CODE = "ERR_PEN_REFUSED";

const isRefusedMessage = (value: unknown): boolean =>
  typeof value === "string" && (value === PEN_REFUSED_ERROR_CODE || value.startsWith(`${PEN_REFUSED_ERROR_CODE}:`));

const isRefusedSocketFailure = (
  socket: Goat2PenSocketLike,
  error: { readonly code?: number; readonly reason?: string; readonly message?: string },
): boolean => {
  if (error.code === PEN_REFUSED_CLOSE_CODE) return true;
  if (isRefusedMessage(error.reason) || isRefusedMessage(error.message)) return true;
  const failure = socket.failure;
  if (typeof failure === "object" && failure !== null) {
    if ((failure as { readonly code?: unknown }).code === PEN_REFUSED_ERROR_CODE) return true;
    if (isRefusedMessage((failure as { readonly message?: unknown }).message)) return true;
  }
  return false;
};

// GOAT 1 #3472/#3473 (P1-01.5): a Pen node of contract v1.8 tells a phone that asks that GOAT there no longer lists it
// (its registration's applied list does not name the phone). The native bridge keeps ERR_PEN_REFUSED as the code, so a
// JS bundle older than the bridge reads it as any 4401, and names ERR_PEN_UNLISTED right after it
// (apps/mobile/src/connection/penTransportBridge.ts buildRustPenOpenError). Only that answer is definite: the phone
// treats it as GOAT 1's refusal (useKeptPerComputer hides what it kept from the machine until it connects again). A
// plain 4401 stays the recheck above, and a node older than v1.8 never sends the marker.
const PEN_UNLISTED_PREFIX = `${PEN_REFUSED_ERROR_CODE}: ERR_PEN_UNLISTED:`;

const isUnlistedSocketFailure = (socket: Goat2PenSocketLike): boolean => {
  const failure = socket.failure;
  if (typeof failure !== "object" || failure === null) return false;
  const message = (failure as { readonly message?: unknown }).message;
  return typeof message === "string" && message.startsWith(PEN_UNLISTED_PREFIX);
};

// Pen contract v1.15: a node with no goat2 registration right now (GOAT there quit, crashed, is updating or restarting)
// says so to a phone that asks; the native bridge names ERR_PEN_UNREGISTERED after ERR_PEN_REFUSED
// (apps/mobile/src/connection/penTransportBridge.ts buildRustPenOpenError). That answer is passing by definition: the
// phone shows GOAT restarting and rechecks soon, and never offers to pair again.
const PEN_UNREGISTERED_PREFIX = `${PEN_REFUSED_ERROR_CODE}: ERR_PEN_UNREGISTERED:`;
const PEN_UNREGISTERED_RECHECK_MS = 5_000;

const isUnregisteredSocketFailure = (socket: Goat2PenSocketLike): boolean => {
  const failure = socket.failure;
  if (typeof failure !== "object" || failure === null) return false;
  const message = (failure as { readonly message?: unknown }).message;
  return typeof message === "string" && message.startsWith(PEN_UNREGISTERED_PREFIX);
};

// A live session Pen ends with 4401 (GOAT's registration ended, or its list dropped this phone) carries no explanation.
// The phone redials soon: a node of v1.8 or later answers that dial with "unregistered" or "unlisted", which settles it,
// and an older node's plain 4401 at dial falls back to the slow recheck above.
const PEN_ENDED_REDIAL_MS = 3_000;

const isRefusedAtDial = (socket: Goat2PenSocketLike): boolean => {
  const failure = socket.failure;
  if (typeof failure !== "object" || failure === null) return false;
  if ((failure as { readonly code?: unknown }).code === PEN_REFUSED_ERROR_CODE) return true;
  return isRefusedMessage((failure as { readonly message?: unknown }).message);
};

const resolveRetryAfterMillis = (
  socket: Goat2PenSocketLike,
  error: { readonly code?: number; readonly reason?: string; readonly message?: string },
): number | undefined => {
  if (!isOverCapSocketFailure(socket, error)) {
    return undefined;
  }
  let retryAfterMillis = PEN_OVER_CAP_BACKOFF_MS;
  if (typeof socket.peekReconnectDelayMs === "function") {
    try {
      const delay = socket.peekReconnectDelayMs();
      if (typeof delay === "number" && Number.isFinite(delay) && delay > 0) {
        retryAfterMillis = Math.max(retryAfterMillis, delay);
      }
    } catch {
      // Fall back to the default OverCap backoff floor below.
    }
  } else if (typeof socket.getReconnectDelayMs === "function" && socket.readyState === 3) {
    try {
      const delay = socket.getReconnectDelayMs();
      if (typeof delay === "number" && Number.isFinite(delay) && delay > 0) {
        retryAfterMillis = Math.max(retryAfterMillis, delay);
      }
    } catch {
      // Fall back to the default OverCap backoff floor below.
    }
  }
  return retryAfterMillis;
};

export const GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP = "computer_use_stop" as const;
export const GOAT2_PHONE_CAPABILITY_HOST_MEMORY = "host_memory" as const;
export const GOAT2_PHONE_CAPABILITY_USAGE_LEDGER = "usage_ledger" as const;
/** The host opens, closes and reopens bot chat tabs (#4246, `bot_chat_tab`). */
export const GOAT2_PHONE_CAPABILITY_BOT_CHAT_TABS = "bot_chat_tabs" as const;

export type Goat2PhoneCapability =
  | typeof GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP
  | typeof GOAT2_PHONE_CAPABILITY_HOST_MEMORY
  | typeof GOAT2_PHONE_CAPABILITY_USAGE_LEDGER
  | typeof GOAT2_PHONE_CAPABILITY_BOT_CHAT_TABS;

export const GOAT2_PHONE_CAPABILITIES_METHOD = "goat2.phoneCapabilities" as const;
/** The paired host's `host_status.softDeleteReceipts` (true, false, or null before a status / from an older host). */
export const GOAT2_SOFT_DELETE_RECEIPTS_METHOD = "goat2.softDeleteReceipts" as const;
/** The paired host's `host_status.mobileRoutineCrud` (true, false, or null before a status / from an older host). */
export const GOAT2_MOBILE_ROUTINE_CRUD_METHOD = "goat2.mobileRoutineCrud" as const;
/** The paired host's `host_status.lanConnections` (Part 8 TS-4): `{ known: false }` before a status, else the status or null. */
export const GOAT2_LAN_CONNECTIONS_METHOD = "goat2.lanConnections" as const;
export const GOAT2_OPEN_MACHINE_METHOD = "goat2.openMachine" as const;
export const GOAT2_SET_MACHINE_INTEREST_METHOD = "goat2.setMachineInterest" as const;
export const GOAT2_COMPUTER_USE_STATES_METHOD = "goat2.computerUseStates" as const;
export const GOAT2_SUBSCRIBE_COMPUTER_USE_STATE_METHOD = "goat2.subscribeComputerUseState" as const;
export const GOAT2_STOP_COMPUTER_USE_METHOD = "goat2.stopComputerUse" as const;
export const GOAT2_RESUME_COMPUTER_USE_METHOD = "goat2.resumeComputerUse" as const;
export const GOAT2_MEMORY_STATUS_METHOD = "goat2.memoryStatus" as const;
export const GOAT2_MEMORY_LIST_FILES_METHOD = "goat2.memoryListFiles" as const;
export const GOAT2_MEMORY_READ_FILE_METHOD = "goat2.memoryReadFile" as const;
export const GOAT2_MEMORY_SEARCH_METHOD = "goat2.memorySearch" as const;

export function hasGoat2PhoneCapability(
  capabilities: ReadonlyArray<string> | undefined,
  capability: Goat2PhoneCapability,
): boolean {
  return Array.isArray(capabilities) && capabilities.includes(capability);
}

export function readGoat2PhoneCapabilities(wire: Wire): Effect.Effect<ReadonlyArray<string>, unknown> {
  return wire.hello.pipe(Effect.map((hello) => [...hello.hello.capabilities]));
}

export type Goat2MachineInterestLevel = "visible" | "focus" | "summary" | "none" | MachineInterest;

function normalizeGoat2MachineInterestLevel(level: Goat2MachineInterestLevel): MachineInterest {
  return level === "none" ? "summary" : level;
}

export interface OpenGoat2MachineInput {
  readonly machine: MachineRef;
  readonly clientRequestId?: string;
}

export interface SetGoat2MachineInterestInput {
  readonly machine: MachineRef;
  readonly level: Goat2MachineInterestLevel;
  readonly clientRequestId?: string;
}

export function openGoat2Machine(wire: Wire, input: OpenGoat2MachineInput) {
  return wire.command(
    { type: "open_machine", machine: input.machine },
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

export function setGoat2MachineInterest(wire: Wire, input: SetGoat2MachineInterestInput) {
  return wire.command(
    {
      type: "set_machine_interest",
      machine: input.machine,
      level: normalizeGoat2MachineInterestLevel(input.level),
    },
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

export interface StopGoat2ComputerUseInput {
  readonly reason?: string;
  readonly clientRequestId?: string;
  readonly threadId?: string;
  readonly machine?: MachineRef;
}

export interface ResumeGoat2ComputerUseInput {
  readonly clientRequestId?: string;
  readonly threadId?: string;
  readonly machine?: MachineRef;
}

function resolveComputerUseMachine(
  wire: Wire,
  input: { readonly threadId?: string; readonly machine?: MachineRef },
): MachineRef | undefined {
  if (input.machine !== undefined) return input.machine;
  if (typeof input.threadId === "string" && input.threadId.length > 0) {
    return wireThread(input.threadId, wire).machine;
  }
  return undefined;
}

export function stopGoat2ComputerUse(wire: Wire, input: StopGoat2ComputerUseInput = {}) {
  const reason =
    typeof input.reason === "string" && input.reason.trim().length > 0
      ? input.reason.trim()
      : undefined;
  const machine = resolveComputerUseMachine(wire, input);
  return wire.command(
    {
      type: "stop_computer_use",
      ...(reason !== undefined ? { reason } : {}),
      ...(machine !== undefined ? { machine } : {}),
    } as CommandBody,
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

export function resumeGoat2ComputerUse(wire: Wire, input: ResumeGoat2ComputerUseInput = {}) {
  const machine = resolveComputerUseMachine(wire, input);
  return wire.command(
    {
      type: "resume_computer_use",
      ...(machine !== undefined ? { machine } : {}),
    } as CommandBody,
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

/**
 * Capability-gated computer-use state stream for mobile consumers.
 * Reuses `wire.computerUseStates` so an initial `computer_use_state` frame received right after
 * `phone_hello` is replayed immediately, while older hosts without `computer_use_stop` complete
 * cleanly with zero wire traffic.
 */
export function subscribeGoat2ComputerUseState(wire: Wire) {
  return Stream.unwrap(
    wire.hello.pipe(
      Effect.map((hello) =>
        hasGoat2PhoneCapability(hello.hello.capabilities, GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP)
          ? wire.computerUseStates
          : Stream.empty,
      ),
    ),
  );
}

export interface Goat2MemoryStatusInput {
  readonly timeoutMs?: number;
}

export interface Goat2MemoryListFilesInput {
  readonly prefix?: string;
  readonly includeConflicts?: boolean;
}

export interface Goat2MemoryReadFileInput {
  readonly path: string;
  readonly includeHistory?: boolean;
}

export interface Goat2MemorySearchInput {
  readonly query: string;
  readonly scope?: MemoryScope;
  readonly limit?: number;
}

export function readGoat2MemoryStatus(
  wire: Wire,
  input: Goat2MemoryStatusInput = {},
): Effect.Effect<MemoryStatusSnapshot | null, unknown> {
  const timeoutMs = input.timeoutMs ?? 4_000;
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!hasGoat2PhoneCapability(hello.hello.capabilities, GOAT2_PHONE_CAPABILITY_HOST_MEMORY)) {
      return null;
    }
    return yield* wire.subscribe({ type: "subscribe_memory" }).pipe(
      Stream.filter(
        (frame): frame is Extract<HostFrame, { type: "memory_status" }> =>
          frame.type === "memory_status",
      ),
      Stream.take(1),
      Stream.runHead,
      Effect.timeoutOption(Duration.millis(timeoutMs)),
      Effect.map((timed) =>
        Option.isSome(timed) && Option.isSome(timed.value) ? timed.value.value.status : null,
      ),
      Effect.catchIf(
        (error): error is Goat2SubscriptionError => error instanceof Goat2SubscriptionError,
        () => Effect.succeed<MemoryStatusSnapshot | null>(null),
      ),
    );
  });
}

export function listGoat2MemoryFiles(
  wire: Wire,
  input: Goat2MemoryListFilesInput = {},
): Effect.Effect<ReadonlyArray<MemoryFileEntry>, unknown> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!hasGoat2PhoneCapability(hello.hello.capabilities, GOAT2_PHONE_CAPABILITY_HOST_MEMORY)) {
      return yield* new Goat2CommandError({
        code: "permission_denied",
        reason: "not_authorized",
        message: "Host memory browsing is not allowed on this phone connection.",
      });
    }
    return yield* wire
      .command({
        type: "memory_list_files",
        ...(input.prefix !== undefined ? { prefix: input.prefix } : {}),
        ...(input.includeConflicts !== undefined
          ? { includeConflicts: input.includeConflicts }
          : {}),
      })
      .pipe(Effect.map((value) => value?.memoryFiles ?? []));
  });
}

export function readGoat2MemoryFile(
  wire: Wire,
  input: Goat2MemoryReadFileInput,
): Effect.Effect<MemoryFileDocument | null, unknown> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!hasGoat2PhoneCapability(hello.hello.capabilities, GOAT2_PHONE_CAPABILITY_HOST_MEMORY)) {
      return yield* new Goat2CommandError({
        code: "permission_denied",
        reason: "not_authorized",
        message: "Host memory browsing is not allowed on this phone connection.",
      });
    }
    return yield* wire
      .command({
        type: "memory_read_file",
        path: input.path,
        ...(input.includeHistory !== undefined ? { includeHistory: input.includeHistory } : {}),
      })
      .pipe(Effect.map((value) => value?.memoryFile ?? null));
  });
}

export function searchGoat2Memory(
  wire: Wire,
  input: Goat2MemorySearchInput,
): Effect.Effect<MemorySearchResult | null, unknown> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!hasGoat2PhoneCapability(hello.hello.capabilities, GOAT2_PHONE_CAPABILITY_HOST_MEMORY)) {
      return null;
    }
    return yield* wire
      .command({
        type: "memory_search",
        query: input.query,
        ...(input.scope !== undefined ? { scope: input.scope } : {}),
        ...(input.limit !== undefined ? { limit: input.limit } : {}),
      })
      .pipe(Effect.map((value) => value?.memorySearch ?? null));
  });
}

const decodeServerSettings = Schema.decodeUnknownSync(ServerSettings);
const decodeModelFavorite = Schema.decodeUnknownOption(ModelFavorite);
const decodeCuaHostStatus = Schema.decodeUnknownSync(CuaHostStatus);
const decodeComputerUseApp = Schema.decodeUnknownSync(ComputerUseApp);
const decodeServerProviderSkill = Schema.decodeUnknownSync(ServerProviderSkill);
const decodeAuthSessionState = Schema.decodeUnknownSync(AuthSessionState);
const isAuthEnvironmentScope = Schema.is(AuthEnvironmentScope);

/** Legacy-host fallback when `phone_hello.scopes` is absent on an older GOAT 2 host. */
const GOAT2_PEN_LEGACY_SESSION_SCOPES: ReadonlyArray<AuthEnvironmentScope> = [
  AuthOrchestrationReadScope,
  AuthOrchestrationOperateScope,
  AuthDiagnosticsReadScope,
  AuthFilesystemReadScope,
];

function buildGoat2SessionState(announcedScopes: ReadonlyArray<string> | undefined): AuthSessionState {
  const scopes: ReadonlyArray<AuthEnvironmentScope> =
    announcedScopes === undefined
      ? GOAT2_PEN_LEGACY_SESSION_SCOPES
      : reconcileGoat2PhoneScopes(announcedScopes.filter(isAuthEnvironmentScope));
  return decodeAuthSessionState({
    authenticated: true,
    auth: {
      policy: "loopback-browser",
      bootstrapMethods: ["one-time-token"],
      sessionMethods: ["browser-session-cookie", "bearer-access-token"],
      sessionCookieName: "goat-session",
    },
    ...authScopeResponse(scopes),
  });
}

function mapComputerUsePlatform(platform: ComputerUsePlatform): "darwin" | "linux" | "win32" | "other" {
  switch (platform) {
    case "macos":
      return "darwin";
    case "windows":
      return "win32";
    case "linux":
      return "linux";
    default:
      return "other";
  }
}

const DESKTOP_APPS_UNAVAILABLE_REASON_TEXT: Readonly<
  Record<DesktopAppsUnavailableReason, string>
> = {
  computer_use_disabled: "Computer use is off for this host.",
  unsupported_platform: "Computer use isn't available on this host.",
  permissions_needed: "Computer use needs Accessibility and Screen Recording permission.",
  helper_unavailable: "The computer use helper is not running.",
};

function isUnavailableComputerUseCommandError(error: unknown): error is Goat2CommandError {
  if (!(error instanceof Goat2CommandError)) return false;
  const reason = error.reason.trim().toLowerCase();
  const code = error.code.trim().toLowerCase();
  return (
    reason === "not_available" ||
    reason === "unsupported" ||
    reason === "unknown_command" ||
    code === "unavailable" ||
    code === "not_available" ||
    code === "unsupported" ||
    code === "unknown_command" ||
    code === "bad_frame"
  );
}

function toV1CuaHostStatus(permissions: ComputerUsePermissions | undefined): CuaHostStatus {
  if (!permissions) {
    const reason = "Computer use isn't available on this host.";
    return decodeCuaHostStatus({
      platform: "other",
      running: false,
      failure: reason,
      display: { capability: "unavailable", reason },
      tools: "unavailable",
    });
  }
  const platform = mapComputerUsePlatform(permissions.platform);
  const enabled = permissions.enabled ?? true;
  const ready = permissions.state === "ready";
  const reason = permissions.nextStep?.trim() || permissions.diagnosticReason?.trim() || undefined;
  const display =
    !ready && reason !== undefined
      ? platform !== "darwin" ||
        permissions.state === "driver_unavailable" ||
        permissions.state === "identity_unverified" ||
        permissions.state === "helper_unreachable"
        ? { capability: "unavailable" as const, reason }
        : permissions.state === "permission_missing"
          ? { capability: "partial" as const, reason }
          : undefined
      : undefined;
  return decodeCuaHostStatus({
    platform,
    running: ready,
    ...(reason !== undefined && !ready ? { failure: reason } : {}),
    ...(display !== undefined ? { display } : {}),
    readiness: toV1CuaReadiness(permissions, ready, reason),
    tools: !enabled ? "off" : ready ? "available" : "unavailable",
  });
}

function toV1CuaGrant(grant: ComputerUsePermissions["accessibility"]) {
  if (grant === "granted") return "granted" as const;
  if (grant === "missing") return "denied" as const;
  return "unknown" as const;
}

/** Why a ready host's capture and tree steps stay unproven. */
const GOAT2_CUA_READY_UNPROVEN =
  "This host reports its computer use permissions in place. It does not report a real window capture or accessibility tree read.";

/**
 * The v1 readiness steps from the host's permissions answer. That answer proves only the grants
 * it names: a ready host found nothing missing when its driver answered a permissions probe, and
 * no answer reports a real capture, tree read or input check. So the helper stays unconfirmed and
 * capture, tree and input stay unchecked, which setup shows as pending or checked once the helper
 * is confirmed, never as ready or unsupported. A ready answer marks capture as waiting for its
 * proof (on a Mac with both grants on, setup says it rechecks before the next agent uses it).
 */
function toV1CuaReadiness(
  permissions: ComputerUsePermissions,
  ready: boolean,
  reason: string | undefined,
): NonNullable<CuaHostStatus["readiness"]> {
  return {
    grants: {
      accessibility: toV1CuaGrant(permissions.accessibility),
      screenCapture: toV1CuaGrant(permissions.screenRecording),
    },
    helper: "unauthenticated",
    capture: ready ? "pending" : "unavailable",
    tree: "unavailable",
    input: "unavailable",
    blockers: [],
    reasons: ready ? [GOAT2_CUA_READY_UNPROVEN] : reason !== undefined ? [reason] : [],
  };
}

function checkGoat2ComputerUse(wire: Wire): Effect.Effect<CuaHostStatus, unknown> {
  return wire.command({ type: "computer_use_permissions" }).pipe(
    Effect.map((value) => toV1CuaHostStatus(value?.computerUsePermissions)),
    Effect.catchIf(isUnavailableComputerUseCommandError, (error) => {
      const reason = error.message.trim() || "Computer use isn't available on this host.";
      return Effect.succeed(
        decodeCuaHostStatus({
          platform: "other",
          running: false,
          failure: reason,
          display: { capability: "unavailable", reason },
          tools: "unavailable",
        }),
      );
    }),
  );
}

function listGoat2ComputerUseApps(
  wire: Wire,
): Effect.Effect<{ readonly apps: ReadonlyArray<ComputerUseApp> }, unknown> {
  return wire.command({ type: "list_desktop_apps" }).pipe(
    Effect.flatMap((value) => {
      const listing = value?.desktopApps;
      if (!listing) {
        return Effect.fail(
          new Goat2CommandError({
            code: "unavailable",
            reason: "not_available",
            message: "Desktop apps listing is not available on this host.",
          }),
        );
      }
      const unavailableReason =
        listing.unavailableReason ??
        (listing.computerUseEnabled === false ? "computer_use_disabled" : undefined);
      if (unavailableReason !== undefined) {
        return Effect.fail(
          new Goat2CommandError({
            code: "unavailable",
            reason: unavailableReason,
            message:
              DESKTOP_APPS_UNAVAILABLE_REASON_TEXT[unavailableReason] ??
              "Computer use isn't available on this host.",
          }),
        );
      }
      const apps: Array<ComputerUseApp> = [];
      for (const app of listing.apps ?? []) {
        const id = app.id.trim();
        const name = app.name.trim();
        if (id.length === 0 || name.length === 0) continue;
        try {
          apps.push(decodeComputerUseApp({ id, name }));
        } catch {
          // Skip malformed entries rather than dropping the whole list.
        }
      }
      return Effect.succeed({ apps });
    }),
  );
}

function rescanGoat2GlobalSkills(
  wire: Wire,
): Effect.Effect<
  { readonly globalSkillsDir: string; readonly skills: ReadonlyArray<ServerProviderSkill> },
  GlobalSkillsRpcError
> {
  return wire.command({ type: "rescan_global_skills" }).pipe(
    Effect.map((value) => {
      const inventory = value?.globalSkills;
      const skills: Array<ServerProviderSkill> = [];
      for (const entry of inventory?.skills ?? []) {
        const name = entry.name.trim();
        const path = entry.path.trim();
        if (name.length === 0 || path.length === 0) continue;
        const displayName = entry.displayName?.trim() || undefined;
        const description = entry.description?.trim() || undefined;
        const scope = entry.scope.trim() || undefined;
        try {
          skills.push(
            decodeServerProviderSkill({
              name,
              path,
              enabled: entry.enabled,
              ...(scope !== undefined ? { scope } : {}),
              ...(displayName !== undefined ? { displayName } : {}),
              ...(description !== undefined ? { description } : {}),
              ...(entry.userInvocationOnly !== undefined
                ? { userInvocationOnly: entry.userInvocationOnly }
                : {}),
              ...(entry.userInvocable !== undefined ? { userInvocable: entry.userInvocable } : {}),
            }),
          );
        } catch {
          // Skip malformed entries rather than failing the whole catalog.
        }
      }
      return {
        globalSkillsDir: inventory?.globalSkillsDir ?? "",
        skills,
      };
    }),
    Effect.mapError(
      (error) =>
        new GlobalSkillsRpcError({
          message:
            error instanceof Goat2CommandError || error instanceof Goat2WireError
              ? error.message
              : error instanceof Error
                ? error.message
                : String(error),
        }),
    ),
  );
}

interface Goat2ServerSettingsInput {
  readonly defaultExecutionMachine?: string;
  readonly favorites?: ReadonlyArray<typeof ModelFavorite.Encoded>;
  readonly enableCua: boolean;
  readonly cuaStrictInputGuards: boolean;
  readonly finalConfirm: boolean;
  readonly enableAgentBrowserAccess: boolean;
  readonly blockedBrowserHosts: ReadonlyArray<string>;
  readonly disabledBuiltInSkills: ReadonlyArray<string>;
  readonly disabledGlobalSkills: ReadonlyArray<string>;
}

// Every person switch the host reports is projected; a missing key would decode to the v1
// default instead (cuaStrictInputGuards: false), so mobile showed the opposite of the host.
// Absent keys take the GOAT 2 host defaults (crates/goat2-contracts/src/settings.rs).
function toV1ServerSettingsInput(
  hostSettings: HostSettings,
  keepsFavorites: boolean,
): Goat2ServerSettingsInput {
  return {
    ...(hostSettings.defaultExecutionMachine !== undefined
      ? { defaultExecutionMachine: hostSettings.defaultExecutionMachine }
      : {}),
    // #6330: a host that keeps stars says so in phone_hello and leaves an empty list out of the feed; on an
    // older host v1 reads null (not kept). An entry v1 would refuse is left out so it cannot fail the decode.
    ...(keepsFavorites
      ? {
          favorites: (hostSettings.modelFavorites ?? []).filter((favorite) =>
            Option.isSome(decodeModelFavorite(favorite)),
          ),
        }
      : {}),
    enableCua: hostSettings.computerUseEnabled ?? true,
    cuaStrictInputGuards: hostSettings.cuaStrictInputGuards ?? true,
    finalConfirm: hostSettings.finalConfirm ?? false,
    enableAgentBrowserAccess: hostSettings.enableAgentBrowserAccess ?? true,
    blockedBrowserHosts: [...(hostSettings.blockedBrowserHosts ?? [])],
    disabledBuiltInSkills: [...hostSettings.disabledBuiltInSkills],
    disabledGlobalSkills: [...hostSettings.disabledGlobalSkills],
  };
}

export const registerGoat2ComputerUseMethods = () => ({
  "goat2.subscribeBrowserOwners": (wire: Wire, input: unknown) =>
    subscribeBrowserOwners(wire, input as { readonly threadId: string }),
  [GOAT2_COMPUTER_USE_STATES_METHOD]: (wire: Wire) => wire.computerUseStates,
  [GOAT2_SUBSCRIBE_COMPUTER_USE_STATE_METHOD]: (wire: Wire) =>
    subscribeGoat2ComputerUseState(wire),
  [GOAT2_STOP_COMPUTER_USE_METHOD]: (wire: Wire, input: unknown) =>
    stopGoat2ComputerUse(wire, (input ?? {}) as StopGoat2ComputerUseInput),
  [GOAT2_RESUME_COMPUTER_USE_METHOD]: (wire: Wire, input: unknown) =>
    resumeGoat2ComputerUse(wire, (input ?? {}) as ResumeGoat2ComputerUseInput),
  [WS_METHODS.serverCheckComputerUse]: (wire: Wire) => checkGoat2ComputerUse(wire),
  [WS_METHODS.computerUseApps]: (wire: Wire) => listGoat2ComputerUseApps(wire),
  [WS_METHODS.computerUseHistory]: (wire: Wire, input: unknown) =>
    readGoat2ComputerUseHistory(wire, input),
  [WS_METHODS.computerUseStatusChanges]: (wire: Wire) =>
    Stream.suspend(() => {
      let revision = 0;
      return wire.computerUseStates.pipe(Stream.map(() => ({ revision: ++revision })));
    }),
  [WS_METHODS.computerUseStopAll]: (wire: Wire, input: unknown) =>
    stopGoat2ComputerUse(wire, (input ?? {}) as StopGoat2ComputerUseInput).pipe(
      Effect.map((value) => ({
        stopped: value?.computerUseState?.emergencyStopped === false ? 0 : 1,
      })),
    ),
  [WS_METHODS.computerUseResume]: (wire: Wire, input: unknown) =>
    resumeGoat2ComputerUse(wire, (input ?? {}) as ResumeGoat2ComputerUseInput).pipe(Effect.as({})),
});

export const registerGoat2SkillsMethods = () => ({
  [GLOBAL_SKILLS_WS_METHODS.globalRescan]: (wire: Wire) => rescanGoat2GlobalSkills(wire),
});

/** #6330: the one host setting a phone saves through server.updateSettings is its model picker stars. */
export const registerGoat2ModelFavoritesMethods = () => ({
  [WS_METHODS.serverUpdateSettings]: (wire: Wire, input: unknown) =>
    updateGoat2ModelFavorites(wire, input, (settings, keepsFavorites) =>
      decodeServerSettings(toV1ServerSettingsInput(settings, keepsFavorites)),
    ),
});

/** Commands used by the mobile artifact library; missing payloads are protocol errors. */
export const registerGoat2ArtifactMethods = () => {
  const command = (wire: Wire, input: unknown, type: string, key: "artifactList" | "artifactDetail" | "artifactText" | "artifactDeleted" | "artifactWrite") =>
    wire.command({ ...(input as object ?? {}), type } as CommandBody).pipe(
      Effect.flatMap((value) => {
        const result = value?.[key];
        return result == null ? Effect.fail(new Error(`Host did not return ${key}`)) : Effect.succeed(result);
      }),
    );
  return {
    "goat2.artifactList": (wire: Wire, input: unknown) => command(wire, input, "artifact_list", "artifactList"),
    "goat2.artifactGet": (wire: Wire, input: unknown) => command(wire, input, "artifact_get", "artifactDetail"),
    "goat2.artifactReadText": (wire: Wire, input: unknown) => command(wire, input, "artifact_read_text", "artifactText"),
    "goat2.artifactSetPinned": (wire: Wire, input: unknown) => command(wire, input, "artifact_set_pinned", "artifactDetail"),
    "goat2.artifactDelete": (wire: Wire, input: unknown) => command(wire, input, "artifact_delete", "artifactDeleted"),
    "goat2.artifactRename": (wire: Wire, input: unknown) => command(wire, input, "artifact_rename", "artifactDetail"),
    "goat2.artifactRestore": (wire: Wire, input: unknown) => command(wire, input, "artifact_restore", "artifactWrite"),
    "goat2.artifactUpdate": (wire: Wire, input: unknown) => command(wire, input, "artifact_update", "artifactWrite"),
    "goat2.artifactSetStarred": (wire: Wire, input: unknown) => command(wire, input, "artifact_set_starred", "artifactDetail"),
  };
};

export const registerGoat2MemoryLibraryMethods = () => ({
  [GOAT2_MEMORY_STATUS_METHOD]: (wire: Wire, input: unknown) =>
    readGoat2MemoryStatus(wire, (input ?? {}) as Goat2MemoryStatusInput),
  [GOAT2_MEMORY_LIST_FILES_METHOD]: (wire: Wire, input: unknown) =>
    listGoat2MemoryFiles(wire, (input ?? {}) as Goat2MemoryListFilesInput),
  [GOAT2_MEMORY_READ_FILE_METHOD]: (wire: Wire, input: unknown) =>
    readGoat2MemoryFile(wire, input as Goat2MemoryReadFileInput),
  [GOAT2_MEMORY_SEARCH_METHOD]: (wire: Wire, input: unknown) =>
    searchGoat2Memory(wire, input as Goat2MemorySearchInput),
});

export const registerGoat2MachineMethods = () => ({
  [GOAT2_PHONE_CAPABILITIES_METHOD]: (wire: Wire) => readGoat2PhoneCapabilities(wire),
  [GOAT2_SOFT_DELETE_RECEIPTS_METHOD]: (wire: Wire) => Effect.sync(() => wire.softDeleteReceipts()),
  [GOAT2_MOBILE_ROUTINE_CRUD_METHOD]: (wire: Wire) => wire.awaitMobileRoutineCrud(),
  [GOAT2_LAN_CONNECTIONS_METHOD]: (wire: Wire) => Effect.sync(() => wire.lanConnections()),
  [GOAT2_OPEN_MACHINE_METHOD]: (wire: Wire, input: unknown) =>
    openGoat2Machine(wire, input as OpenGoat2MachineInput),
  [GOAT2_SET_MACHINE_INTEREST_METHOD]: (wire: Wire, input: unknown) =>
    setGoat2MachineInterest(wire, input as SetGoat2MachineInterestInput),
  [GOAT2_MACHINE_NEW_THREAD_OPTIONS_METHOD]: (wire: Wire, input: unknown) =>
    readGoat2MachineNewThreadOptions(wire, input as Goat2MachineNewThreadOptionsInput),
});

export function registerGoat2BoardMethods() {
  return {
    "goat2.remoteBoard": (wire: Wire) => wire.remoteBoardChanges,
    "goat2.subscribeBoard": (wire: Wire, raw: unknown) => {
      const input = raw as { boardId: string; machine?: MachineRef; afterSeq?: number; epoch?: string; v2?: boolean };
      type Event = { type: "subscribed"; subscription: BoardSubscription } | { type: "update"; update: BoardUpdate };
      return Stream.callback<Event, unknown>(queue => Effect.gen(function* () {
        const buffered: BoardUpdate[] = [];
        let subscribed = false;
        const offer = (update: BoardUpdate) => {
          if (!subscribed) { buffered.push(update); return; }
          Queue.offerUnsafe(queue, { type: "update", update });
          if (update.type === "resync") Queue.endUnsafe(queue);
        };
        yield* Effect.acquireRelease(
          Effect.sync(() => wire.onBoardUpdate(input.boardId, offer, error => Queue.failCauseUnsafe(queue, Cause.fail(error)), input.machine)),
          remove => Effect.sync(() => {
            if (!remove()) return;
            Effect.runFork(Effect.suspend(() => wire.isClosed() || wire.hasBoardWatchers(input.boardId, input.machine)
              ? Effect.void
              : wire.command({ type: "unsubscribe_board", boardId: input.boardId, ...(input.machine && { machine: input.machine }) }, { omitClientRequestId: true }).pipe(Effect.ignore)));
          }),
        );
        const value = yield* wire.command({ type: "subscribe_board", ...input }, { omitClientRequestId: true });
        if (!value?.boardSubscription) return yield* Effect.fail(new Goat2WireError({ message: "Missing board subscription" }));
        Queue.offerUnsafe(queue, { type: "subscribed", subscription: value.boardSubscription });
        subscribed = true;
        for (const update of buffered) { offer(update); if (update.type === "resync") break; }
      }), { bufferSize: Infinity });
    },
    "goat2.boardAction": (wire: Wire, input: unknown) => {
      const value = input as BoardWsAction | { machine: MachineRef; action: BoardWsAction };
      const target = "machine" in value ? { machine: value.machine, action: value.action } : { action: value };
      return wire.command({ type: "board_action", ...target } as CommandBody).pipe(
        Effect.flatMap(value => value?.boardAction ? Effect.succeed(value.boardAction) : Effect.fail(new Goat2WireError({ message: "Missing board action result" }))),
      );
    },
  };
}

export const goat2Methods: Record<
  string,
  (wire: Wire, input: unknown) => Effect.Effect<unknown, unknown> | Stream.Stream<unknown, unknown>
> = Object.assign(
  Object.create(null),
  registerGoat2Methods(),
  registerGoat2BoardMethods(),
  registerGoat2MachineMethods(),
  registerGoat2ComputerUseMethods(),
  registerGoat2DeviceMethods(),
  registerGoat2LiveViewMethods(),
  registerGoat2SkillsMethods(),
  registerGoat2ModelFavoritesMethods(),
  registerGoat2MemoryLibraryMethods(),
  registerGoat2ArtifactMethods(),
  registerGoat2UsageMethods(),
  registerGoat2WorkspaceMethods(),
  registerGoat2TerminalMethods(),
  registerGoat2GitMethods(),
  registerGoat2SearchMethods(),
  registerGoat2HistorySearchMethods(),
  registerGoat2BotMethods(),
  registerGoat2ServerUpdateMethods(),
  registerGoat2BotChannelMethods(),
  registerGoat2BotModelPolicyMethods(),
  registerGoat2PoolBrainMethods(),
  registerGoat2MediaMethods(),
  registerGoat2McpAppMethods(),
  registerGoat2MemoryMethods(),
  registerGoat2AppearanceMethods(),
  registerGoat2SessionMethods(),
  registerGoat2HandoffMethods(),
  registerGoat2PrMethods(),
  registerGoat2PrReadMethods(),
  { [WS_METHODS.gitPreparePullRequestThread]: (wire: Wire, input: unknown) => prepareGoat2PullRequestThread(wire, Schema.decodeUnknownSync(GitPreparePullRequestThreadInput)(input)) },
  registerGoat2PrWriteMethods(),
  registerGoat2ProjectMethods(),
  registerGoat2ScheduledTaskMethods(),
  registerGoat2SlackChannelMethods(),
  registerGoat2UnifiedBotChannelMethods(),
  registerGoat2UnifiedBotApiMethods(),
  registerGoat2NotificationsMethods(),
  registerGoat2RemoteLiveAccessMethods(),
);

/** A socket can finish authentication and receive status while it is still a candidate.
 * Only the supervisor publishes a session. Probes never have an observer. */
export interface PenSessionObserver {
  botPreview?(preview: ReturnType<typeof goat2BotPreview>): void;
  identified(environmentId: string, scopes: readonly string[] | undefined): void;
  status(frame: Extract<HostFrame, { type: "host_status" }> | null): void;
  apply(): void;
  retire(): void;
}

const socketObservers = new WeakMap<Socket.WebSocketLike, PenSessionObserver>();
const sessionObservers = new WeakMap<RpcSession, Pick<PenSessionObserver, "apply" | "retire">>();

export function observePenSocket(socket: Socket.WebSocketLike, observer: PenSessionObserver) {
  socketObservers.set(socket, observer);
  return () => socketObservers.delete(socket);
}

export function applyPenSession(session: RpcSession) {
  sessionObservers.get(session)?.apply();
}

export function retirePenSession(session: RpcSession) {
  const observer = sessionObservers.get(session);
  sessionObservers.delete(session);
  observer?.retire();
}

export const makeGoat2RpcSession = (
  connection: PreparedConnection,
  socket: Socket.WebSocketLike,
  options: {
    newId?: () => string;
    recordIdentity?: boolean;
    silenceTimeoutMs?: number;
    subscribeProvidersOnConnect?: boolean;
    fetchImpl?: typeof fetch;
    /** The client's keepalive cadence; the lease scales its unanswered-request check to it (connectedLease.ts). */
    pingInterval?: Duration.Input;
  } = {},
) =>
  Effect.gen(function* () {
    const target = connection.target;
    if (target._tag !== "Goat2PenConnectionTarget")
      return yield* new ConnectionBlockedError({
        reason: "configuration",
        detail: "Expected a Pen target.",
      });
    const identity = yield* Effect.serviceOption(Goat2MachineIdentity);
    const identityValue = Option.getOrUndefined(identity);
    const newId = options.newId ?? identityValue?.newId;
    const wire = yield* makeGoat2Wire(socket, {
      ...(newId ? { newId } : {}),
      ...(options.silenceTimeoutMs === undefined ? {} : { silenceTimeoutMs: options.silenceTimeoutMs }),
      hostNodeId: target.nodeId,
    });
    const identityFetch = identityValue?.fetchHttp;
    const fetchImpl: typeof fetch | undefined =
      options.fetchImpl ??
      (identityFetch !== undefined
        ? ((input: RequestInfo | URL, init?: RequestInit) => identityFetch(input, init, target))
        : undefined);
    bindGoat2DeviceHttpContext(wire, {
      httpBaseUrl: connection.httpBaseUrl,
      httpAuthorization: connection.httpAuthorization,
      ...(fetchImpl !== undefined ? { fetchImpl } : {}),
    });
    const penSocket = socket as Goat2PenSocketLike;
    const mapError = (error: { code?: number; reason?: string; message?: string }) => {
      if (error instanceof Goat2WireError && (error.kind === "server_too_old" || error.kind === "server_too_new")) {
        return new ConnectionBlockedError({
          reason: "unsupported",
          detail: error.message,
        });
      }
      if (isUnlistedSocketFailure(penSocket)) {
        return new ConnectionBlockedError({
          reason: "permission",
          hop: "server",
          detail: `${connection.label} no longer lists this phone (it was removed or replaced there). Pair this phone with ${connection.label} again.`,
        });
      }
      if (isUnregisteredSocketFailure(penSocket)) {
        return new ConnectionTransientError({
          reason: "transport",
          hop: "server",
          detail: `GOAT on ${connection.label} is not running right now (it quit, or is updating or restarting). Reconnecting when it is back.`,
          retryAfterMillis: PEN_UNREGISTERED_RECHECK_MS,
        });
      }
      if (error.code === PEN_REFUSED_CLOSE_CODE && !isRefusedAtDial(penSocket)) {
        return new ConnectionTransientError({
          reason: "transport",
          hop: "server",
          detail: `${connection.label} ended this connection (GOAT there may be restarting). Reconnecting.`,
          retryAfterMillis: PEN_ENDED_REDIAL_MS,
        });
      }
      if (isRefusedSocketFailure(penSocket, error)) {
        return new ConnectionTransientError({
          reason: "transport",
          hop: "server",
          detail: `GOAT on ${connection.label} is not running, or ${connection.label} no longer lists this phone (it was removed or replaced there). If GOAT is running on ${connection.label}, pair this phone with it again.`,
          retryAfterMillis: PEN_REFUSED_RECHECK_MS,
        });
      }
      const retryAfterMillis = resolveRetryAfterMillis(penSocket, error);
      return new ConnectionTransientError({
        reason: "transport",
        detail: `${connection.label} disconnected: ${error.reason ?? error.message ?? "socket closed"}`,
        ...(retryAfterMillis !== undefined ? { retryAfterMillis } : {}),
      });
    };
    const observer = options.recordIdentity === false ? undefined : socketObservers.get(socket);
    let fleet: FleetInterestSession | undefined;
    yield* Effect.addFinalizer(() => Effect.sync(() => fleet?.close()));
    const getHello = yield* wire.hello.pipe(
      Effect.mapError(mapError),
      Effect.flatMap((h) =>
        target.environmentId && target.environmentId !== h.environmentId
          ? Effect.fail(
              environmentMismatchError({
                expected: target.environmentId,
                actual: EnvironmentId.make(h.environmentId),
              }),
            )
          : Effect.succeed(h),
      ),
      Effect.tap((hello) => Effect.sync(() => {
        if (options.recordIdentity !== false) {
          const send = (operation: Effect.Effect<unknown, unknown>) => {
            Effect.runFork(operation.pipe(
              Effect.catch((error) => Effect.logWarning("GOAT 2 machine interest failed", error)),
            ));
          };
          // The shared coordinator's frames go out as host commands; send runs each one and logs a failure.
          fleet = new FleetInterestSession(
            hello.environmentId,
            hello.environmentId,
            machineInterestSinkFromTransport({ send: (frame) => send(wire.command(frame)) }),
            "candidate",
          );
        }
        observer?.identified(hello.environmentId, hello.scopes);
        observer?.botPreview?.(goat2BotPreview(wire, hello.environmentId));
      })),
      Effect.cached,
    );
    const sessionScope = yield* Scope.Scope;
    const ready = getHello.pipe(Effect.asVoid);
    if (options.recordIdentity !== false) {
      yield* getHello.pipe(
        Effect.flatMap(() => {
          const owner = fleet;
          if (!owner) return Effect.void;
          return followGoat2Fleet(wire, (machines, homeNodeId) => {
            if (homeNodeId !== undefined) owner.update(machines, homeNodeId);
          }).pipe(Effect.ensuring(Effect.sync(() => owner.invalidateFleet())));
        }),
        Effect.catch((error) => Effect.logWarning("GOAT 2 fleet subscription failed", error)),
        Effect.forkIn(sessionScope),
      );
      // One host_status subscription per identified session feeds the remote panel and fork capabilities
      // (remotePanels, remoteSideChatFork), Pull (gitPull) and automatic commit/branch/PR text (gitTextGeneration). Probe sessions
      // (recordIdentity false) subscribe to neither.
      const gitTextOwner = {};
      if (target.environmentId) {
        const environmentId = target.environmentId;
        beginGitTextGeneration(environmentId, gitTextOwner);
        yield* Effect.addFinalizer(() => Effect.sync(() => clearGitTextGeneration(environmentId, gitTextOwner)));
      }
      yield* getHello.pipe(
        Effect.flatMap((hello) => Effect.scoped(Effect.gen(function* () {
          const owner = {};
          yield* Effect.sync(() => registerGitPullCapability(hello.environmentId, owner));
          yield* Effect.addFinalizer(() => Effect.sync(() => clearGitPullCapability(hello.environmentId, owner)));
          yield* Effect.sync(() => beginGitTextGeneration(hello.environmentId, gitTextOwner));
          yield* Effect.addFinalizer(() => Effect.sync(() => clearGitTextGeneration(hello.environmentId, gitTextOwner)));
          yield* Effect.addFinalizer(() => Effect.sync(() => clearRemotePanelCapability(hello.environmentId, wire)));
          yield* Effect.addFinalizer(() => Effect.sync(() => clearRemoteSideChatForkCapability(hello.environmentId, wire)));
          yield* Effect.addFinalizer(() => Effect.sync(() => clearRemoteThreadCommandsCapability(hello.environmentId, wire)));
          yield* Effect.addFinalizer(() => Effect.sync(() => clearPoolBrainStatus(hello.environmentId, wire)));
          // The wire invokes this synchronously for this subId alone, including errors and teardown.
          const roster = goat2HubRoster(wire);
          yield* wire.subscribe({ type: "subscribe_host_status" }, (frame) => {
            roster.status(frame);
            observer?.status(frame?.type === "host_status" ? frame : null);
          }).pipe(
            Stream.runForEach((frame) => Effect.sync(() => {
              if (frame.type !== "host_status") return;
              setRemotePanelCapability(hello.environmentId, wire, frame.remotePanels === true);
              setRemoteSideChatForkCapability(hello.environmentId, wire, frame.remoteSideChatFork === true);
              setRemoteThreadCommandsCapability(hello.environmentId, wire, frame.remoteThreadCommands === true);
              setGitPullCapability(hello.environmentId, owner, frame.gitPull === true);
              setGitTextGeneration(hello.environmentId, gitTextOwner, frame.gitTextGeneration === true);
              setPoolBrainStatus(hello.environmentId, wire, frame.poolBrain);
            })),
          );
        }))),
        Effect.catch(() => Effect.void),
        Effect.forkIn(sessionScope),
      );
    }
    // An identified session already holds one host_status subscription above, which feeds the wire's own status
    // reading too; a second one doubled every host_status frame on the phone's socket.
    if (options.recordIdentity === false) {
      yield* getHello.pipe(
        Effect.andThen(wire.subscribe({ type: "subscribe_host_status" }, goat2HubRoster(wire).status).pipe(Stream.runDrain)),
        Effect.catch(() => Effect.void),
        Effect.forkIn(sessionScope),
      );
    }
    const liveConfigStateRef = yield* Ref.make<{
      readonly revision: number;
      readonly providers: ReadonlyArray<ServerProvider>;
      readonly providerHandoff: boolean;
      readonly settingsInput: Goat2ServerSettingsInput;
    }>({
      revision: 0,
      providers: [],
      providerHandoff: false,
      settingsInput: {
        enableCua: true,
        cuaStrictInputGuards: true,
        finalConfirm: false,
        enableAgentBrowserAccess: true,
        blockedBrowserHosts: [],
        disabledBuiltInSkills: [],
        disabledGlobalSkills: [],
      },
    });
    const configUpdates = yield* PubSub.sliding<{
      readonly revision: number;
      readonly event:
        | ServerConfigStreamProviderStatusesEvent
        | ServerConfigStreamSettingsUpdatedEvent;
    }>(32);
    const providersStreamStarted = yield* Ref.make(false);
    const settingsStreamStarted = yield* Ref.make(false);
    const ensureProvidersSubscription = Effect.gen(function* () {
      if (yield* Ref.getAndSet(providersStreamStarted, true)) return;
      yield* getHello.pipe(
        Effect.andThen(
          subscribeGoat2ProviderUpdates(wire).pipe(
            Stream.runForEach(({ event, providerHandoff }) =>
              Ref.updateAndGet(liveConfigStateRef, (current) => ({
                ...current,
                revision: current.revision + 1,
                providers: event.payload.providers,
                providerHandoff,
              })).pipe(
                Effect.flatMap((next) =>
                  PubSub.publish(configUpdates, { revision: next.revision, event }),
                ),
              ),
            ),
          ),
        ),
        Effect.catch(() => Effect.void),
        Effect.forkIn(sessionScope),
      );
    });
    const ensureSettingsSubscription = Effect.gen(function* () {
      if (yield* Ref.getAndSet(settingsStreamStarted, true)) return;
      yield* getHello.pipe(
        Effect.flatMap((hello) =>
          wire.subscribe({ type: "subscribe_settings" }).pipe(
            Stream.runForEach((frame) => {
              if (frame.type !== "settings") return Effect.void;
              const canWrite = hello.scopes === undefined || hello.scopes.includes("settings:write");
              fleet?.updateExecutionSettings(executionSettingsFromFrame(frame, canWrite));
              const settingsInput = toV1ServerSettingsInput(
                frame.settings,
                hello.hello.capabilities.includes(GOAT2_PHONE_CAPABILITY_MODEL_FAVORITES),
              );
              const settings = decodeServerSettings(settingsInput);
              const event: ServerConfigStreamSettingsUpdatedEvent = {
                version: 1,
                type: "settingsUpdated",
                payload: { settings },
              };
              return Ref.updateAndGet(liveConfigStateRef, (current) => ({
                ...current,
                revision: current.revision + 1,
                settingsInput,
              })).pipe(
                Effect.flatMap((next) =>
                  PubSub.publish(configUpdates, { revision: next.revision, event }),
                ),
              );
            }),
          ),
        ),
        Effect.ensuring(Effect.sync(() =>
          fleet?.updateExecutionSettings({ canWrite: false, executionMachineReadFailed: true }),
        )),
        Effect.catch(() => Effect.void),
        Effect.forkIn(sessionScope),
      );
    });
    const shouldSubscribeProvidersOnConnect =
      options.subscribeProvidersOnConnect ?? options.recordIdentity !== false;
    if (shouldSubscribeProvidersOnConnect) {
      yield* ensureProvidersSubscription;
      yield* ensureSettingsSubscription;
    }
    if (options.recordIdentity !== false && Option.isSome(identity)) {
      const service = identity.value;
      const write = (operation: () => Promise<void>) =>
        Effect.gen(function* () {
          for (let attempt = 0; attempt < 5; attempt++) {
            const result = yield* Effect.tryPromise({ try: operation, catch: (e) => e }).pipe(
              Effect.result,
            );
            if (result._tag === "Success") return;
            if (!service.isBusyError(result.failure) || attempt === 4) {
              yield* Effect.logWarning("Could not save GOAT 2 machine identity", result.failure);
              return;
            }
            yield* Effect.sleep(`${2 ** attempt} seconds`);
          }
        });
      yield* getHello.pipe(
        Effect.flatMap((h) =>
          Effect.gen(function* () {
            if (!target.environmentId)
              yield* write(() =>
                service.completeMachineIdentity(target.nodeId, {
                  environmentId: h.environmentId,
                  label: h.label,
                }),
              );
            yield* write(() =>
              service.noteMachineSession(target.nodeId, target.phoneKeyRef, h.phoneId),
            );
            const notePushTarget = service.notePushTarget;
            if (notePushTarget !== undefined) {
              yield* Effect.tryPromise(() =>
                notePushTarget(h.environmentId, target.phoneKeyRef, h.push ?? null),
              ).pipe(
                Effect.catch((cause) =>
                  Effect.logWarning("Could not hand the machine's push target over", cause),
                ),
              );
            }
          }),
        ),
        Effect.catch(() => Effect.void),
        Effect.forkScoped,
      );
    }
    // Paths, platform, auth and settings are stand-ins until GOAT 2 exposes configuration.
    const initialConfigWithRevision = Effect.gen(function* () {
      const h = yield* getHello;
      const hostCapabilities = new Set(h.hello.capabilities);
      const attachmentsSupported =
        hostCapabilities.has("attachments") || hostCapabilities.has("http_tunnel");
      const { revision, providers, settingsInput } = yield* Ref.get(liveConfigStateRef);
      const config = Schema.decodeUnknownSync(ServerConfig)({
        environment: {
          environmentId: h.environmentId,
          label: h.label,
          platform: { os: "linux", arch: "x64" },
          serverVersion: h.hello.hostVersion,
          capabilities: {
            builtInSkills: [...MESSAGE_NAMED_BUILTIN_SKILLS],
            devDisciplineSkill: true,
            inlineMessageContext: true,
            // GOAT 2 hosts enforce blocked browser hosts in both browsers (Track 6A-2), so the capability is not
            // denied here; the host list is projected with the other person switches.
            serverResolvedCommandContext: true,
            threadStop: true,
            threadForkWorkspace: true,
            vcsBranchStatus: true,
            ...(attachmentsSupported
              ? {
                  attachmentUploads: true,
                  fileAttachments: { maxUploadBytes: PROVIDER_SEND_TURN_MAX_FILE_BYTES },
                  goatBotAttachments: true,
                }
              : {}),
            pullRequests: true,
            pullRequestChecks: true,
            threadPullRequests: true,
            threadSettlement: true,
            threadAutoSettlement: true,
            threadAutoSettleOptOut: true,
            threadSnooze: true,
            threadPinning: true,
            threadPinReorder: true,
            threadTitleRegeneration: true,
            threadVisitedTracking: true,
            projectOrganization: true,
            commandOutputStreaming: true,
            channelLedger: true,
            goatBotStatus: true,
            goatBotTaskChanges: true,
            // channel.listBotThreads: a bot's Home work, from the threads its session thread started.
            goatBotTaskThreads: true,
            goatBotProfiles: true,
            goatBotProfileEdit: true,
            goatBotMemberModelEdit: true,
            goatBotMembers: true,
            goatBotNotes: true,
            goatBotInstructions: true,
            goatBotProfileColor: true,
            // Isolation is a host memory setting, so only a host that serves memory takes it.
            ...(hostCapabilities.has(GOAT2_PHONE_CAPABILITY_HOST_MEMORY)
              ? { goatBotMemoryIsolation: true }
              : {}),
            ...(hostCapabilities.has(GOAT2_PHONE_CAPABILITY_BOT_CHAT_TABS) ? { goatBotChatTabs: true } : {}),
            hostProviderEnablement: true,
          },
        },
        auth: {
          policy: "loopback-browser",
          bootstrapMethods: ["one-time-token"],
          sessionMethods: ["browser-session-cookie", "bearer-access-token"],
          sessionCookieName: "goat-session",
        },
        cwd: "/",
        keybindingsConfigPath: "/",
        keybindings: [],
        issues: [],
        providers: [...providers],
        availableEditors: [],
        observability: {
          logsDirectoryPath: "/",
          localTracingEnabled: false,
          otlpTracesEnabled: false,
          otlpMetricsEnabled: false,
          otlpLogsEnabled: false,
        },
        settings: settingsInput,
        threadSnapshotPagination: true,
        threadResumeCompletionMarker: true,
      });
      return { revision, config };
    });
    const initialConfig = initialConfigWithRevision.pipe(Effect.map(({ config }) => config));
    const sessionState = getHello.pipe(Effect.map((h) => buildGoat2SessionState(h.scopes)));
    const closed = wire.closed.pipe(Effect.mapError(mapError));
    const client = new Proxy(
      {},
      {
        get(_obj, key) {
          if (typeof key !== "string") return undefined;
          return (input: unknown) => {
            if (key === WS_METHODS.serverGetConfig) return initialConfig;
            const handler = goat2Methods[key];
            const readCommand = ({
              [WS_METHODS.pullRequestsFilesViewed]: "pull_request_viewed_files",
              [WS_METHODS.pullRequestsSetFilesViewed]: "pull_request_set_file_viewed",
              "pullRequests.activity": "pull_request_timeline", "pullRequests.diff": "pull_request_diff", "pullRequests.diffFileContents": "pull_request_diff_file_contents", "pullRequests.linkedThreads": "pull_request_linked_threads", "git.preparePullRequestThread": "git_prepare_pull_request_thread", "pullRequests.runAction": "pull_request_run_action", "pullRequests.update": "pull_request_update", "pullRequests.comment": "pull_request_comment", "pullRequests.updateComment": "pull_request_update_comment", "pullRequests.submitReview": "pull_request_submit_review", "pullRequests.replyToThread": "pull_request_reply_thread", "pullRequests.setThreadResolution": "pull_request_set_thread_resolution", "pullRequests.setReaction": "pull_request_set_reaction", "pullRequests.requestReviewers": "pull_request_request_reviewers", "pullRequests.setLabels": "pull_request_set_labels", "pullRequests.reviewerCandidates": "pull_request_reviewer_candidates", "pullRequests.labelCandidates": "pull_request_label_candidates" } as Record<string, string>)[key];
            if (handler && !readCommand) return handler(wire, input);
            // The unknown-tag cause makes durable subscriptions wait for a new session instead of retrying.
            const reason = new Socket.SocketReadError({ cause: new Error(`Unknown request tag: ${key}`) });
            Object.defineProperty(reason, "message", {
              value: `Method "${key}" is not supported by this host`,
            });
            const error = new RpcClientError.RpcClientError({
              reason,
            });
            if (handler && readCommand) {
              return wire.awaitPullRequestMethod(readCommand).pipe(
                Effect.flatMap((supported) => supported
                  ? handler(wire, input) as Effect.Effect<unknown, unknown>
                  : Effect.fail(error)),
              );
            }
            const rpc = WsRpcGroup.requests.get(key as never);
            return rpc && RpcSchema.isStreamSchema(rpc.successSchema)
              ? Stream.fail(error)
              : Effect.fail(error);
          };
        },
      },
    ) as WsRpcProtocolClient;
    const session: RpcSession = {
      client,
      ready,
      initialConfig,
      sessionState,
      subscribeServerConfig: () =>
        Stream.unwrap(
          Effect.gen(function* () {
            const subscription = yield* PubSub.subscribe(configUpdates);
            yield* ensureProvidersSubscription;
            yield* ensureSettingsSubscription;
            const { revision, config } = yield* initialConfigWithRevision;
            return Stream.concat(
              Stream.succeed({ version: 1 as const, type: "snapshot" as const, config }),
              Stream.merge(
                Stream.fromSubscription(subscription).pipe(
                  Stream.filter((entry) => entry.revision > revision),
                  Stream.map((entry) => entry.event),
                ),
                Stream.fromEffect(closed).pipe(
                  Stream.mapError(
                    (error) =>
                      new RpcClientError.RpcClientError({
                        reason: new RpcClientError.RpcClientDefect({
                          message: error.message,
                          cause: error,
                        }),
                      }),
                  ),
                  Stream.drain,
                ),
                { haltStrategy: "right" },
              ),
            );
          }).pipe(
            Effect.mapError(
              (error) =>
                new RpcClientError.RpcClientError({
                  reason: new RpcClientError.RpcClientDefect({
                    message: error.message,
                    cause: error,
                  }),
                }),
            ),
          ),
        ),
      // A real round trip (GOAT 1 probed with an RPC too): a socket the OS killed while the app
      // was in background still reports open here and only a reply proves the host hears it.
      probe: ready.pipe(
        Effect.andThen(
          Effect.suspend(() => {
            if (!wire.responsive || socket.readyState >= 2) {
              // Past its silence deadline by the wall clock (a wake after a long sleep, before the watchdog's own
              // timer ran): end the wire now, so the lease sees the close at once instead of when that timer runs.
              if (socket.readyState < 2) wire.expireIfSilent();
              const retryAfterMillis =
                socket.readyState >= 2 ? resolveRetryAfterMillis(penSocket, {}) : undefined;
              return Effect.fail(
                new ConnectionTransientError({
                  reason: "transport",
                  detail: `${connection.label} disconnected.`,
                  ...(retryAfterMillis !== undefined ? { retryAfterMillis } : {}),
                }),
              );
            }
            return wire.probe.pipe(Effect.mapError(mapError));
          }),
        ),
      ),
      inboundFrames: Effect.sync(() => wire.inboundFrames),
      awaitingReply: Effect.sync(() => wire.awaitingReply),
      ...(options.pingInterval === undefined ? {} : { pingInterval: options.pingInterval }),
      closed,
    };
    // A validated upgrade can still lose to the relay. Keep both feeds private until
    // the supervisor publishes this session, even on clients without a socket observer.
    if (options.recordIdentity !== false) {
      sessionObservers.set(session, {
        apply() {
          fleet?.apply();
          observer?.apply();
        },
        retire() {
          fleet?.close();
          observer?.retire();
        },
      });
    }
    return session;
  });

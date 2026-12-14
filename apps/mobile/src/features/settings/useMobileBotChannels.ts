// Settings › Channels on the phone: unified multi-platform bot channels (Slack, Discord, Telegram)
// via goat2.botChannel.* when `host_status.botChannels` is true, with transparent fallback to
// `useMobileSlackChannel` on older hosts.
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import {
  GOAT2_BOT_CHANNEL_METHODS,
  isMobileBotChannelPhoneOp,
  redactBotChannelSecrets,
  type ChannelConnectionConfig,
  type ChannelLinkedUserView,
  type ChannelPlatform,
  type Goat2BotChannelOpResult,
  type Goat2BotChannelsAvailability,
  type MobileBotChannelPhoneOp,
} from "@goat2/client/bot-channels";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useEffect, useState } from "react";
import { Linking } from "react-native";

import { connectionAtomRuntime } from "../../connection/runtime";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { useEnvironments } from "../../state/environments";
import { useAtomCommand } from "../../state/use-atom-command";
import { openSystemAuthBrowser } from "../cloud/mobileOAuth";
import { formatSettingsError } from "./components/settingsErrorCopy";
import {
  BOT_CHANNEL_MOBILE_CALLBACK_URI,
  TELEGRAM_OFFICIAL_BOT_HANDLE,
  isBotChannelDeepLinkSafeUrl,
  parseBotChannelOAuthCallback,
  type MobileBotChannelsState,
} from "./mobileBotChannels";
import { useMobileSlackChannel, type MobileSlackChannel } from "./useMobileSlackChannel";

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;

/** Calls one `goat2.botChannel.*` method on the paired computer's session; null when absent. */
export const callGoat2BotChannelCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "bot channels",
  execute: Effect.fn("MobileBotChannels.call")(function* (input: {
    readonly method: string;
    readonly payload?: unknown;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return null;
    const method = (session.value.client as unknown as DynamicClient)[input.method];
    if (typeof method !== "function") return null;
    return yield* method(input.payload).pipe(Effect.catch(() => Effect.succeed(null)));
  }),
});

function makeUnreachableResult(message: string): Goat2BotChannelOpResult {
  return { ok: false, reason: "unreachable", message };
}

function makeLocalUiOnlyResult(message: string): Goat2BotChannelOpResult {
  return { ok: false, reason: "local_ui_only", message };
}

function asBotChannelOpResult(
  value: unknown,
  unreachable: Goat2BotChannelOpResult,
): Goat2BotChannelOpResult {
  return typeof value === "object" && value !== null && "ok" in value
    ? (value as Goat2BotChannelOpResult)
    : unreachable;
}

function asBotChannelsAvailability(value: unknown): Goat2BotChannelsAvailability | null {
  return value === "available" || value === "disabled" || value === "unsupported" ? value : null;
}

export type MobileBotChannelConnectErrorCode =
  | "missing_oauth_url"
  | "unsafe_deeplink"
  | "telegram_open_failed"
  | "browser_open_failed"
  | "cancelled"
  | "missing_connection"
  | "host_error";

export type MobileBotChannelConnectOutcome =
  | { readonly ok: true; readonly kind: "oauth_completed"; readonly connection: ChannelConnectionConfig }
  | { readonly ok: true; readonly kind: "telegram_deeplink"; readonly botHandle: string; readonly authorizeUrl: string }
  | {
      readonly ok: false;
      readonly cancelled?: boolean;
      readonly errorCode: MobileBotChannelConnectErrorCode;
      readonly message: string;
    };

export interface MobileBotChannels {
  readonly state: MobileBotChannelsState | null;
  readonly legacySlack: MobileSlackChannel;
  readonly refresh: () => void;
  readonly run: (op: MobileBotChannelPhoneOp) => Promise<Goat2BotChannelOpResult>;
  readonly connectPlatform: (
    platform: ChannelPlatform,
    options?: { readonly connectionId?: string },
  ) => Promise<MobileBotChannelConnectOutcome>;
}

export interface MobileBotChannelsDeps {
  readonly openAuthBrowser?: typeof openSystemAuthBrowser;
  readonly openUrl?: (url: string) => Promise<unknown>;
}

type CallFn = (args: {
  readonly environmentId: EnvironmentId;
  readonly input: { readonly method: string; readonly payload?: unknown };
}) => Promise<AsyncResult.AsyncResult<unknown, unknown>>;

async function fetchConnectionsAndLinkedUsers(
  call: CallFn,
  environmentId: EnvironmentId,
  computer: string,
  unreachable: Goat2BotChannelOpResult,
  unexpectedListMessage: string,
): Promise<MobileBotChannelsState> {
  const listAnswer = await call({
    environmentId,
    input: { method: GOAT2_BOT_CHANNEL_METHODS.op, payload: { op: "list_connections" } },
  });
  const listResult = AsyncResult.isSuccess(listAnswer)
    ? asBotChannelOpResult(listAnswer.value, unreachable)
    : unreachable;
  if (!listResult.ok) {
    return { kind: "error", computer, message: redactBotChannelSecrets(listResult.message) };
  }
  if (listResult.result.kind !== "connections") {
    return { kind: "error", computer, message: unexpectedListMessage };
  }
  const connections = listResult.result.connections;
  const details = await Promise.all(
    connections.map(async (conn) => {
      const detailAnswer = await call({
        environmentId,
        input: {
          method: GOAT2_BOT_CHANNEL_METHODS.op,
          payload: { op: "get_connection", platform: conn.platform, connectionId: conn.connectionId },
        },
      });
      const detailResult = AsyncResult.isSuccess(detailAnswer)
        ? asBotChannelOpResult(detailAnswer.value, unreachable)
        : null;
      if (detailResult?.ok && detailResult.result.kind === "connection") {
        return {
          connectionId: conn.connectionId,
          connection: detailResult.result.connection,
          linkedUsers: detailResult.result.linkedUsers,
        };
      }
      return {
        connectionId: conn.connectionId,
        connection: conn,
        linkedUsers: [] as ReadonlyArray<ChannelLinkedUserView>,
      };
    }),
  );
  const mergedConnections = details.map((item) => item.connection);
  const linkedUsersByConnection: Record<string, ReadonlyArray<ChannelLinkedUserView>> = {};
  for (const item of details) {
    linkedUsersByConnection[item.connectionId] = item.linkedUsers;
  }
  return {
    kind: "ready",
    computer,
    connections: mergedConnections,
    linkedUsersByConnection,
  };
}

function applyBotChannelOpToState(
  prev: MobileBotChannelsState,
  result: Goat2BotChannelOpResult & { readonly ok: true },
): MobileBotChannelsState {
  if (prev.kind !== "ready") return prev;
  const payload = result.result;
  if (payload.kind === "connections") {
    return { ...prev, connections: payload.connections };
  }
  if (payload.kind === "connection") {
    const updated = payload.connection;
    const exists = prev.connections.some((c) => c.connectionId === updated.connectionId);
    const connections = exists
      ? prev.connections.map((c) => (c.connectionId === updated.connectionId ? updated : c))
      : [...prev.connections, updated];
    return {
      ...prev,
      connections,
      linkedUsersByConnection: {
        ...prev.linkedUsersByConnection,
        [updated.connectionId]: payload.linkedUsers,
      },
    };
  }
  if (payload.kind === "ping" && payload.connection) {
    const updated = payload.connection;
    return {
      ...prev,
      connections: prev.connections.map((c) =>
        c.connectionId === updated.connectionId ? updated : c,
      ),
    };
  }
  return prev;
}

async function runTelegramDeepLink(
  authorizeUrl: string,
  deepLinkBotHandle: string | undefined,
  openUrlOverride: ((url: string) => Promise<unknown>) | undefined,
  gt: SafeGTFn,
): Promise<MobileBotChannelConnectOutcome> {
  if (!isBotChannelDeepLinkSafeUrl(authorizeUrl)) {
    return {
      ok: false,
      errorCode: "unsafe_deeplink",
      message: gt("Telegram deep-link URL was rejected."),
    };
  }
  try {
    const open = openUrlOverride ?? ((url: string) => Linking.openURL(url));
    await open(authorizeUrl);
    return {
      ok: true,
      kind: "telegram_deeplink",
      botHandle: deepLinkBotHandle?.trim() || TELEGRAM_OFFICIAL_BOT_HANDLE,
      authorizeUrl,
    };
  } catch {
    return {
      ok: false,
      errorCode: "telegram_open_failed",
      message: gt("Couldn't open Telegram on this device."),
    };
  }
}

async function openBrowserForChannelOAuth(
  authorizeUrl: string,
  openAuthOverride: typeof openSystemAuthBrowser | undefined,
  gt: SafeGTFn,
): Promise<
  | { readonly ok: true; readonly result: Awaited<ReturnType<typeof openSystemAuthBrowser>> }
  | { readonly ok: false; readonly message: string }
> {
  const openAuth = openAuthOverride ?? openSystemAuthBrowser;
  const browserFallback = gt("Couldn't open system browser.");
  try {
    const result = await openAuth(authorizeUrl, BOT_CHANNEL_MOBILE_CALLBACK_URI);
    return { ok: true, result };
  } catch (error) {
    const raw = error instanceof Error ? error.message : browserFallback;
    return {
      ok: false,
      message: formatSettingsError(redactBotChannelSecrets(raw), browserFallback),
    };
  }
}

async function runConnectPlatformFlow(
  params: {
    readonly platform: ChannelPlatform;
    readonly connectionId?: string;
    readonly run: (op: MobileBotChannelPhoneOp) => Promise<Goat2BotChannelOpResult>;
    readonly refresh: () => void;
    readonly deps?: MobileBotChannelsDeps;
  },
  gt: SafeGTFn,
): Promise<MobileBotChannelConnectOutcome> {
  const { platform, connectionId, run, refresh, deps } = params;
  const startResult = await run({
    op: "start_oauth",
    platform,
    ...(connectionId ? { connectionId } : {}),
    ...(platform !== "telegram" ? { callbackOrigin: BOT_CHANNEL_MOBILE_CALLBACK_URI } : {}),
    clientSurface: "mobile",
  });
  if (!startResult.ok) {
    return {
      ok: false,
      errorCode: "host_error",
      message: redactBotChannelSecrets(startResult.message),
    };
  }
  if (startResult.result.kind !== "oauth_start") {
    return {
      ok: false,
      errorCode: "missing_oauth_url",
      message: gt("The computer did not return an onboarding URL."),
    };
  }

  const oauthStart = startResult.result.oauthStart;
  if (platform === "telegram") {
    return runTelegramDeepLink(
      oauthStart.authorizeUrl,
      oauthStart.deepLinkBotHandle,
      deps?.openUrl,
      gt,
    );
  }

  const browserOutcome = await openBrowserForChannelOAuth(
    oauthStart.authorizeUrl,
    deps?.openAuthBrowser,
    gt,
  );
  if (!browserOutcome.ok) {
    return {
      ok: false,
      errorCode: "browser_open_failed",
      message: browserOutcome.message,
    };
  }

  if (browserOutcome.result.type !== "success") {
    return {
      ok: false,
      cancelled: true,
      errorCode: "cancelled",
      message: gt("Connection was cancelled."),
    };
  }

  const parsed = parseBotChannelOAuthCallback(
    browserOutcome.result.url,
    BOT_CHANNEL_MOBILE_CALLBACK_URI,
    oauthStart.state,
    gt,
  );
  if (!parsed.ok) {
    return { ok: false, errorCode: "host_error", message: parsed.error };
  }

  const completeResult = await run({
    op: "complete_oauth",
    platform,
    state: parsed.state,
    handoffCode: parsed.handoffCode,
  });
  if (!completeResult.ok) {
    return {
      ok: false,
      errorCode: "host_error",
      message: redactBotChannelSecrets(completeResult.message),
    };
  }
  if (completeResult.result.kind !== "connection") {
    refresh();
    return {
      ok: false,
      errorCode: "missing_connection",
      message: gt("The computer finished OAuth without returning the connection."),
    };
  }
  return {
    ok: true,
    kind: "oauth_completed",
    connection: completeResult.result.connection,
  };
}

/**
 * Multi-platform bot channels for the selected paired computer, falling back to legacy Slack
 * (`useMobileSlackChannel`) whenever the computer does not advertise `host_status.botChannels`.
 */
export function useMobileBotChannels(
  environmentId: EnvironmentId | null,
  deps?: MobileBotChannelsDeps,
): MobileBotChannels {
  const gt = useSafeGT();
  const call = useAtomCommand(callGoat2BotChannelCommand, { reportFailure: false });
  const { presentationById } = useEnvironments();
  const presentation = environmentId === null ? undefined : presentationById.get(environmentId);
  const computer =
    presentation?.entry.target.label ?? (environmentId === null ? "" : gt("Saved machine"));
  const unreachableMessage = gt("Couldn't reach the computer. Try again.");
  const localUiOnlyMessage = gt(
    "Disconnect and Remove stay in the GOAT desktop app: Settings › Channels.",
  );
  const unexpectedListMessage = gt("Unexpected channel list response.");
  const connected = presentation?.connection.phase === "connected";
  const [revision, setRevision] = useState(0);
  const [read, setRead] = useState<{
    readonly key: string;
    readonly state: MobileBotChannelsState;
  } | null>(null);
  const key =
    environmentId === null
      ? null
      : `${environmentId}\u0000${String(connected)}\u0000${String(revision)}`;

  // oxlint-disable-next-line goat/react-effect-budget -- reads unified bot channels when the computer, connection, or refresh changes.
  useEffect(() => {
    if (environmentId === null || key === null || !connected) return;
    let live = true;
    const unreachable = makeUnreachableResult(unreachableMessage);
    void call({
      environmentId,
      input: { method: GOAT2_BOT_CHANNEL_METHODS.availability },
    })
      .then((availabilityResult): Promise<MobileBotChannelsState> => {
        const availability = AsyncResult.isSuccess(availabilityResult)
          ? asBotChannelsAvailability(availabilityResult.value)
          : null;
        if (availability !== "available") {
          return Promise.resolve({ kind: "legacy_slack", computer });
        }
        return fetchConnectionsAndLinkedUsers(
          call,
          environmentId,
          computer,
          unreachable,
          unexpectedListMessage,
        );
      })
      .then((nextState) => {
        if (live) setRead({ key, state: nextState });
      });
    return () => {
      live = false;
    };
  }, [call, environmentId, key, connected, computer, unreachableMessage, unexpectedListMessage]);

  // A manual refresh keeps the last list only for this uninterrupted connection.
  const sameComputer = read !== null && environmentId !== null && connected &&
    read.key.startsWith(environmentId + "\u0000true\u0000");
  if (read !== null && !sameComputer) setRead(null);
  const currentRead = sameComputer && (read.key === key || read.state.kind === "ready") ? read.state : null;
  const legacyEnvId = currentRead?.kind === "legacy_slack" ? environmentId : null;
  const legacySlack = useMobileSlackChannel(legacyEnvId);

  const state: MobileBotChannelsState | null =
    environmentId === null
      ? { kind: "no_computer" }
      : !connected
        ? { kind: "offline", computer }
        : currentRead ?? { kind: "checking", computer };

  const refresh = () => setRevision((n) => n + 1);

  const run = async (op: MobileBotChannelPhoneOp): Promise<Goat2BotChannelOpResult> => {
    const unreachable = makeUnreachableResult(unreachableMessage);
    if (environmentId === null || key === null) return unreachable;
    if (!isMobileBotChannelPhoneOp(op)) return makeLocalUiOnlyResult(localUiOnlyMessage);
    const answer = await call({
      environmentId,
      input: { method: GOAT2_BOT_CHANNEL_METHODS.op, payload: op },
    });
    const result = AsyncResult.isSuccess(answer)
      ? asBotChannelOpResult(answer.value, unreachable)
      : unreachable;
    if (result.ok) {
      setRead((prev) =>
        prev && prev.key === key
          ? { key, state: applyBotChannelOpToState(prev.state, result) }
          : prev,
      );
    }
    return result;
  };

  const connectPlatform = (
    platform: ChannelPlatform,
    options?: { readonly connectionId?: string },
  ): Promise<MobileBotChannelConnectOutcome> =>
    runConnectPlatformFlow(
      {
        platform,
        connectionId: options?.connectionId,
        run,
        refresh,
        deps,
      },
      gt,
    );

  return { state, legacySlack, refresh, run, connectPlatform };
}

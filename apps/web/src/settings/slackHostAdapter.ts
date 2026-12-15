// Host adapter for Settings › Channels › Slack: the `slack_channel` command (one tagged op per
// call) behind the `host_status.slackChannel` capability. Tokens go out only on credential writes and
// never come back; every answer carries the connection without them.
import type { HostClient } from "../host/client.ts";
import type { CommandResult } from "../host/wire.ts";
import { webT } from "../i18n/index.ts";
import type {
  SlackChannelOption,
  SlackChannelList,
  SlackChannelOp,
  SlackChannelResult,
  SlackConnectionConfig,
  SlackLinkCodeResult,
  SlackLinkedUser,
  SlackPingResult,
  SlackSettingsSavePayload,
} from "./slackSettingsModel.ts";
import type { SlackToolOptIns } from "@goat2/contracts-rs";

export type SlackHostState =
  | { readonly kind: "ready"; readonly config: SlackConnectionConfig | null; readonly linkedUsers: readonly SlackLinkedUser[] }
  | { readonly kind: "unavailable"; readonly message?: string | undefined }
  | { readonly kind: "disconnected" }
  | { readonly kind: "error"; readonly message: string };

export interface SlackHostSnapshot {
  readonly config: SlackConnectionConfig | null;
  readonly linkedUsers: readonly SlackLinkedUser[];
}

export type { SlackChannelList };

const CAPABILITY_PROBE_TIMEOUT_MS = 1_500;
/** Saving verifies the tokens with Slack and starts the bridge: allow more than a plain read. */
const SLACK_COMMAND_TIMEOUT_MS = 45_000;

/** Resolves with the host's `slackChannel` flag (false when it never says, as older hosts do). */
export function probeSlackSupport(client: HostClient): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    let settled = false;
    let stop: (() => void) | null = null;
    const finish = (supported: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      stop?.();
      stop = null;
      resolve(supported);
    };
    const timer = setTimeout(() => finish(false), CAPABILITY_PROBE_TIMEOUT_MS);
    try {
      stop = client.watchHostStatus((status) => {
        if (status !== null) finish(status.slackChannel === true);
      });
      if (settled) {
        stop();
        stop = null;
      }
    } catch {
      finish(false);
    }
  });
}

function snapshotOf(result: SlackChannelResult): SlackHostSnapshot {
  return {
    config: result.config ?? null,
    linkedUsers: result.linkedUsers.map((user) => ({
      slackUserId: user.slackUserId,
      goatAccountId: user.goatAccountId,
      linkedAt: user.linkedAt,
    })),
  };
}

class SlackCommandError extends Error {
  readonly unavailable: boolean;
  constructor(message: string, unavailable: boolean) {
    super(message);
    this.unavailable = unavailable;
  }
}

function resultOf(result: CommandResult): SlackChannelResult {
  if (!result.ok) {
    const reason = result.error?.reason ?? "";
    const unavailable =
      reason === "not_available" || reason === "not_connected" || reason === "bad_frame" || reason === "unsupported";
    throw new SlackCommandError(result.error?.message || webT("slack.host.requestFailed"), unavailable);
  }
  const value = result.value?.slackChannel;
  if (value === undefined) {
    throw new SlackCommandError(webT("slack.host.noAnswer"), true);
  }
  return value;
}

export interface SlackHostPort {
  load(): Promise<SlackHostState>;
  save(payload: SlackSettingsSavePayload): Promise<SlackHostSnapshot>;
  testPing(connectionId: string): Promise<{ readonly ping: SlackPingResult; readonly snapshot: SlackHostSnapshot }>;
  reconnect(connectionId: string): Promise<SlackHostSnapshot>;
  disconnect(connectionId: string): Promise<SlackHostSnapshot>;
  generateLinkCode(connectionId: string): Promise<{ readonly code: SlackLinkCodeResult; readonly snapshot: SlackHostSnapshot }>;
  unlinkUser(connectionId: string, slackUserId: string): Promise<SlackHostSnapshot>;
  /** The token-free `set_tool_opt_ins` op: only the Slack tool opt-ins change, nothing restarts. */
  saveToolOptIns(connectionId: string, toolOptIns: SlackToolOptIns, teamId?: string, expectedToolOptIns?: SlackToolOptIns): Promise<SlackHostSnapshot>;
  /** Team-bound write on a unified card. Never resubmit bot credentials or routing. */
  saveSearchToken(connectionId: string, teamId: string, token: string | null): Promise<SlackHostSnapshot>;
  /** Saves (a token) or removes (null) the search user token through `configure`, keeping `config`'s settings. */
  saveUserToken(config: SlackConnectionConfig, token: string | null): Promise<SlackHostSnapshot>;
  /** The `list_channels` op. Never rejects: any failure answers `unavailable`, so the page keeps manual entry. */
  listChannels(connectionId?: string): Promise<SlackChannelList>;
}

export function createSlackHostPort(client: HostClient): SlackHostPort {
  const send = async (request: SlackChannelOp): Promise<SlackChannelResult> =>
    resultOf(await client.command({ type: "slack_channel", request }, undefined, { timeoutMs: SLACK_COMMAND_TIMEOUT_MS }));

  return {
    async load() {
      if (client.getSnapshot().connection !== "open") return { kind: "disconnected" };
      if (!(await probeSlackSupport(client))) return { kind: "unavailable" };
      try {
        return { kind: "ready", ...snapshotOf(await send({ op: "get_settings" })) };
      } catch (error: unknown) {
        if (error instanceof SlackCommandError && error.unavailable) {
          return { kind: "unavailable", message: error.message };
        }
        return { kind: "error", message: error instanceof Error ? error.message : webT("slack.host.loadFailed") };
      }
    },
    async save(payload) {
      const credentials = payload.credentials;
      return snapshotOf(
        await send({
          op: "configure",
          ...(payload.connectionId !== undefined ? { connectionId: payload.connectionId } : {}),
          enabled: payload.enabled,
          authMode: payload.authMode,
          unlinkedRuntimeModeCeiling: payload.unlinkedRuntimeModeCeiling,
          channelScope: payload.channelScope,
          allowedChannelIds: [...payload.allowedChannelIds],
          botBindings: payload.botBindings.map((binding) => ({ ...binding })),
          ...(credentials !== undefined
            ? {
                credentials: {
                  ...(credentials.appToken ? { appToken: credentials.appToken } : {}),
                  ...(credentials.botToken ? { botToken: credentials.botToken } : {}),
                  ...(credentials.signingSecret ? { signingSecret: credentials.signingSecret } : {}),
                  clearCredentials: credentials.clearCredentials === true,
                },
              }
            : {}),
        }),
      );
    },
    async saveToolOptIns(connectionId, toolOptIns, teamId, expectedToolOptIns) {
      if (teamId === undefined && expectedToolOptIns === undefined) {
        return snapshotOf(await send({ op: "set_tool_opt_ins", connectionId, toolOptIns }));
      }
      if (!teamId || !expectedToolOptIns) throw new Error(webT("settings.channels.host.unexpectedReply"));
      return snapshotOf(await send({ op: "set_tool_opt_ins", connectionId, teamId, expectedToolOptIns, toolOptIns }));
    },
    async saveSearchToken(connectionId, teamId, token) {
      return snapshotOf(await send({ op: "set_search_token", connectionId, teamId, ...(token === null ? {} : { userToken: token }) }));
    },
    async saveUserToken(config, token) {
      return snapshotOf(
        await send({
          op: "configure",
          connectionId: config.connectionId,
          enabled: config.enabled,
          authMode: config.authMode,
          unlinkedRuntimeModeCeiling: config.unlinkedRuntimeModeCeiling,
          channelScope: config.channelScope,
          allowedChannelIds: [...config.allowedChannelIds],
          botBindings: config.botBindings.map((binding) => ({ ...binding })),
          credentials: token === null ? { clearUserToken: true, clearCredentials: false } : { userToken: token, clearUserToken: false, clearCredentials: false },
        }),
      );
    },
    async testPing(connectionId) {
      const result = await send({ op: "test_ping", connectionId });
      const ping = result.ping;
      return {
        snapshot: snapshotOf(result),
        ping:
          ping === undefined
            ? { ok: false, message: webT("slack.host.noPing") }
            : {
                ok: ping.ok,
                ready: ping.ready,
                status: ping.status,
                message: ping.message,
                ...(ping.latencyMs !== undefined ? { latencyMs: ping.latencyMs } : {}),
                ...(ping.teamName !== undefined ? { teamName: ping.teamName } : {}),
                ...(ping.botUserId !== undefined ? { botUserId: ping.botUserId } : {}),
                ...(ping.leaseSeq !== undefined ? { leaseSeq: ping.leaseSeq } : {}),
                connectionId,
              },
      };
    },
    async reconnect(connectionId) {
      return snapshotOf(await send({ op: "reconnect", connectionId }));
    },
    async disconnect(connectionId) {
      return snapshotOf(await send({ op: "disconnect", connectionId }));
    },
    async generateLinkCode(connectionId) {
      const result = await send({ op: "issue_link_code", connectionId });
      if (result.linkCode === undefined) throw new Error(webT("slack.host.noLinkCode"));
      return { code: { code: result.linkCode.code, expiresAt: result.linkCode.expiresAt }, snapshot: snapshotOf(result) };
    },
    async unlinkUser(connectionId, slackUserId) {
      return snapshotOf(await send({ op: "unlink_user", connectionId, slackUserId }));
    },
    async listChannels(connectionId) {
      try {
        const result = await send({ op: "list_channels", ...(connectionId !== undefined ? { connectionId } : {}) });
        if (result.channels === undefined) return { kind: "unavailable" };
        return {
          kind: "listed",
          channels: result.channels.map((channel) => ({
            id: channel.id,
            name: channel.name,
            isPrivate: channel.isPrivate,
            isMember: channel.isMember,
          })),
        };
      } catch (error: unknown) {
        return { kind: "unavailable", message: error instanceof Error ? error.message : undefined };
      }
    },
  };
}


// Settings > Channels: unified Slack, Discord, and Telegram messaging connectors in one 720px stack.
// Opening a platform (`?channel=slack|discord|telegram`) drills into its dedicated setup & management page.
import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import type { ChannelConnectionConfig, ChannelPlatform as MessengerPlatform } from "@goat2/client/bot-channels";
import type { ChannelConnectionStatus, ChannelPlatform } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { ChannelPlatformLogo } from "../bot-home/BotChromeChips.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import {
  useBotChannelsHost,
  type BotChannelHostPort,
  type UseBotChannelsHostResult,
} from "./botChannelHostAdapter.ts";
import {
  CHANNEL_STATUS_META,
  ChannelNotice,
  ChannelPrimaryButton,
  ChannelStatusPill,
} from "./ChannelCommonParts.tsx";
import { DiscordSettingsPage } from "./DiscordSettingsPage.tsx";
import { SETTINGS_CHANNELS_PATH, parseSettingsChannel } from "./SettingsMode.tsx";
import { SidecarSlotsSection } from "./SidecarSlotsSection.tsx";
import { SlackSettingsPage } from "./SlackSettingsPage.tsx";
import { TelegramSettingsPage } from "./TelegramSettingsPage.tsx";
import { CARD_STYLE, SECONDARY_BUTTON, StatusPill } from "./projects/styles.tsx";
import {
  createSlackHostPort,
  type SlackHostPort,
  type SlackHostSnapshot,
  type SlackHostState,
} from "./slackHostAdapter.ts";
import type { SlackBotOption, SlackChannelOption } from "./slackSettingsModel.ts";

export { SETTINGS_CHANNELS_PATH };

interface PlatformRowSpec {
  readonly id: MessengerPlatform;
  readonly nameKey: WebTranslationKey;
  readonly descriptionKey: WebTranslationKey;
}

const PLATFORMS: readonly PlatformRowSpec[] = [
  { id: "slack", nameKey: "settings.channels.platform.slack", descriptionKey: "settings.channels.slackDescription" },
  { id: "discord", nameKey: "settings.channels.platform.discord", descriptionKey: "settings.channels.discordDescription" },
  { id: "telegram", nameKey: "settings.channels.platform.telegram", descriptionKey: "settings.channels.telegramDescription" },
];

const NO_SUBSCRIBE = () => () => {};

function connectionOf(client: HostClient | null): () => string {
  return () => client?.getSnapshot().connection ?? "closed";
}

function useSlackHost(override: SlackHostPort | null | undefined): {
  readonly state: SlackHostState | null;
  readonly port: SlackHostPort | null;
  readonly apply: (snapshot: SlackHostSnapshot) => void;
  readonly retry: () => void;
} {
  const client = useOptionalHostClient();
  const connection = useSyncExternalStore(client ? client.subscribe : NO_SUBSCRIBE, connectionOf(client));
  const port = override !== undefined ? override : client ? createSlackHostPort(client) : null;
  const [state, setState] = useState<SlackHostState | null>(null);
  const [attempt, setAttempt] = useState(0);
  // ratchet-allow react-effect-hooks -- loads legacy Socket Mode Slack settings from the host when client, connection or retry changes
  useEffect(() => {
    const loader = override !== undefined ? override : client ? createSlackHostPort(client) : null;
    if (!loader || (override === undefined && connection !== "open")) {
      setState({ kind: "disconnected" });
      return;
    }
    let live = true;
    void loader.load().then((next) => {
      if (live) setState(next);
    });
    return () => {
      live = false;
    };
  }, [client, override, connection, attempt]);
  return {
    state,
    port,
    apply: (snapshot) => setState({ kind: "ready", config: snapshot.config, linkedUsers: snapshot.linkedUsers }),
    retry: () => setAttempt((n) => n + 1),
  };
}

function aggregateStatus(connections: readonly ChannelConnectionConfig[]): ChannelConnectionStatus | null {
  if (connections.length === 0) return null;
  if (connections.some((c) => c.status === "connected")) return "connected";
  if (connections.some((c) => c.status === "reconnecting")) return "reconnecting";
  if (connections.some((c) => c.status === "connecting")) return "connecting";
  if (connections.some((c) => c.status === "error")) return "error";
  return "disabled";
}

function connectionSummaryText(
  platform: MessengerPlatform,
  connections: readonly ChannelConnectionConfig[],
  webT: (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string,
): string {
  if (connections.length === 0) return webT("settings.channels.summary.none");
  const connected = connections.filter((c) => c.status === "connected");
  const count = connected.length > 0 ? connected.length : connections.length;
  if (connected.length === 0) return webT("settings.channels.summary.configuredCount", { count });
  if (platform === "slack") {
    return count === 1
      ? webT("settings.channels.summary.slackOne")
      : webT("settings.channels.summary.slackMany", { count });
  }
  if (platform === "discord") {
    return count === 1
      ? webT("settings.channels.summary.discordOne")
      : webT("settings.channels.summary.discordMany", { count });
  }
  const handle = connected.find((c) => c.botHandle)?.botHandle;
  if (handle) {
    return count === 1
      ? webT("settings.channels.summary.telegramBotChatOne", { handle })
      : webT("settings.channels.summary.telegramBotChatMany", { handle, count });
  }
  return count === 1
    ? webT("settings.channels.summary.telegramOne")
    : webT("settings.channels.summary.telegramMany", { count });
}

function BackBar({ onBack }: { readonly onBack: () => void }) {
  const webT = useWebT();
  return (
    <button type="button" data-channels-back="" onClick={onBack} style={{ ...SECONDARY_BUTTON, alignSelf: "flex-start" }}>
      {webT("settings.channels.back")}
    </button>
  );
}

function SlackChannelPage({
  slack,
  botChannels,
  availableBots,
  availableChannels,
  onBack,
}: {
  readonly slack: ReturnType<typeof useSlackHost>;
  readonly botChannels: UseBotChannelsHostResult;
  readonly availableBots?: ReadonlyArray<SlackBotOption> | undefined;
  readonly availableChannels?: ReadonlyArray<SlackChannelOption> | undefined;
  readonly onBack: () => void;
}) {
  const webT = useWebT();
  const { state, port, apply, retry } = slack;
  const botChannelsReady = botChannels.state?.kind === "ready" && botChannels.port !== null;
  const slackWorkspaces =
    botChannels.state?.kind === "ready"
      ? botChannels.state.connections.filter((c) => c.platform === "slack")
      : [];

  if (!botChannelsReady && (state === null || port === null || state.kind !== "ready")) {
    const message =
      state === null
        ? webT("settings.channels.slackChecking")
        : state.kind === "unavailable"
          ? webT("settings.channels.slackUnavailable")
          : state.kind === "disconnected"
            ? webT("settings.channels.slackDisconnected")
            : state.kind === "error"
              ? state.message
              : "";
    return (
      <div
        data-settings-page="channels"
        data-channel-detail="slack"
        style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 14, padding: "28px 36px 48px", minWidth: 0 }}
      >
        <BackBar onBack={onBack} />
        <ChannelNotice tone={state?.kind === "error" ? "error" : "muted"} dataAttr={{ "data-slack-host-notice": "" }}>
          {message}
        </ChannelNotice>
        {state !== null && state.kind !== "unavailable" ? (
          <button type="button" onClick={retry} style={{ ...SECONDARY_BUTTON, alignSelf: "flex-start" }}>
            {webT("settings.channels.retry")}
          </button>
        ) : null}
      </div>
    );
  }

  const readyConfig = state?.kind === "ready" ? state.config : null;
  const readyUsers = state?.kind === "ready" ? state.linkedUsers : [];

  return (
    <div data-channel-detail="slack" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
      <div style={{ width: "100%", maxWidth: 720, margin: "0 auto", padding: "16px 36px 0", boxSizing: "border-box" }}>
        <BackBar onBack={onBack} />
      </div>
      <SlackSettingsPage
        config={readyConfig}
        linkedUsers={readyUsers}
        {...(availableBots !== undefined ? { availableBots } : {})}
        {...(availableChannels !== undefined ? { availableChannels } : {})}
        {...(botChannelsReady && botChannels.port
          ? {
              botChannelPort: botChannels.port,
              workspaceToolsPort: state?.kind === "ready" ? port : null,
              workspaces: slackWorkspaces,
              onUpsertWorkspace: (connection) => {
                botChannels.upsertConnection(connection);
                if (readyConfig?.connectionId === connection.connectionId) retry();
              },
              onRemoveWorkspace: (connectionId) => {
                botChannels.removeFromState(connectionId);
                if (readyConfig?.connectionId === connectionId) retry();
              },
              onReloadWorkspaces: botChannels.retry,
            }
          : {})}
        {...(port && state?.kind === "ready"
          ? {
              onListChannels: (connectionId: string) => port.listChannels(connectionId),
              onRetryLoad: retry,
              onSave: async (payload) => apply(await port.save(payload)),
              onTestPing: async (connectionId: string) => {
                const answer = await port.testPing(connectionId);
                apply(answer.snapshot);
                return answer.ping;
              },
              onReconnect: async (connectionId: string) => apply(await port.reconnect(connectionId)),
              onDisconnect: async (connectionId: string) => apply(await port.disconnect(connectionId)),
              onGenerateLinkCode: async (connectionId: string) => {
                const answer = await port.generateLinkCode(connectionId);
                apply(answer.snapshot);
                return answer.code;
              },
              onUnlinkUser: async (connectionId: string, slackUserId: string) =>
                apply(await port.unlinkUser(connectionId, slackUserId)),
              onSaveToolOptIns: async (connectionId: string, optIns) => apply(await port.saveToolOptIns(connectionId, optIns)),
              onSaveUserToken: async (_connectionId: string, token: string | null) => {
                if (readyConfig !== null) apply(await port.saveUserToken(readyConfig, token));
              },
            }
          : {})}
      />
    </div>
  );
}

function PlatformChannelPage({
  platform,
  botChannels,
  availableBots,
  onBack,
}: {
  readonly platform: "discord" | "telegram";
  readonly botChannels: UseBotChannelsHostResult;
  readonly availableBots?: ReadonlyArray<SlackBotOption> | undefined;
  readonly onBack: () => void;
}) {
  const webT = useWebT();
  const { state, port, upsertConnection, removeFromState, retry } = botChannels;

  if (state === null || port === null || state.kind !== "ready") {
    const message =
      state === null
        ? webT("settings.channels.checking")
        : state.kind === "unavailable"
          ? webT("settings.channels.hostUnavailable")
          : state.kind === "disconnected"
          ? webT("settings.channels.disconnected")
          : state.kind === "error"
            ? state.message
            : "";
    return (
      <div
        data-settings-page="channels"
        data-channel-detail={platform}
        style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 14, padding: "28px 36px 48px", minWidth: 0 }}
      >
        <BackBar onBack={onBack} />
        <ChannelNotice tone={state?.kind === "error" ? "error" : "muted"}>{message}</ChannelNotice>
        {state !== null && state.kind !== "unavailable" ? (
          <button type="button" onClick={retry} style={{ ...SECONDARY_BUTTON, alignSelf: "flex-start" }}>
            {webT("settings.channels.retry")}
          </button>
        ) : null}
      </div>
    );
  }

  const list = state.connections.filter((c) => c.platform === platform);

  return (
    <div data-channel-detail={platform} style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
      <div style={{ width: "100%", maxWidth: 720, margin: "0 auto", padding: "16px 36px 0", boxSizing: "border-box" }}>
        <BackBar onBack={onBack} />
      </div>
      {platform === "discord" ? (
        <DiscordSettingsPage
          port={port}
          connections={list}
          availableBots={availableBots}
          onUpsertConnection={upsertConnection}
          onRemoveConnection={removeFromState}
          onRetryLoad={retry}
        />
      ) : (
        <TelegramSettingsPage
          port={port}
          connections={list}
          availableBots={availableBots}
          onUpsertConnection={upsertConnection}
          onRemoveConnection={removeFromState}
          onRetryLoad={retry}
        />
      )}
    </div>
  );
}

export interface ChannelsSettingsMainProps {
  /** `slack` | `discord` | `telegram` opens that platform's detail page; anything else shows the overview. */
  readonly channel?: ChannelPlatform | string | null | undefined;
  readonly onOpenChannel?: ((channel: ChannelPlatform | null) => void) | undefined;
  readonly availableBots?: ReadonlyArray<SlackBotOption> | undefined;
  /** Channels for the Slack picker once the host lists them. */
  readonly availableChannels?: ReadonlyArray<SlackChannelOption> | undefined;
  /** Test seam: a legacy Slack port in place of the host client's. */
  readonly slackPort?: SlackHostPort | null | undefined;
  /** Test seam: a unified bot_channel port in place of the host client's. */
  readonly botChannelPort?: BotChannelHostPort | null | undefined;
  /** When embedded inside SettingsPageShell (Bots & Channels), omit outer page padding/centering. */
  readonly embedded?: boolean | undefined;
}

export function ChannelsSettingsMain({
  channel = null,
  onOpenChannel,
  availableBots,
  availableChannels,
  slackPort,
  botChannelPort,
  embedded = false,
}: ChannelsSettingsMainProps) {
  const webT = useWebT();
  const slack = useSlackHost(slackPort);
  const botChannels = useBotChannelsHost(botChannelPort);
  const [localChannel, setLocalChannel] = useState<ChannelPlatform | null>(null);
  const open = (next: ChannelPlatform | null) => (onOpenChannel ? onOpenChannel(next) : setLocalChannel(next));
  const shown = parseSettingsChannel(onOpenChannel ? channel : localChannel);

  if (shown === "slack") {
    return (
      <SlackChannelPage
        slack={slack}
        botChannels={botChannels}
        availableBots={availableBots}
        availableChannels={availableChannels}
        onBack={() => open(null)}
      />
    );
  }

  if (shown === "discord" || shown === "telegram") {
    return (
      <PlatformChannelPage
        platform={shown}
        botChannels={botChannels}
        availableBots={availableBots}
        onBack={() => open(null)}
      />
    );
  }

  const botState = botChannels.state;
  const botReady = botState?.kind === "ready";
  const allConnections = botReady ? botState.connections : [];
  const sidecarHost = botChannels.sidecars;
  const sidecarPort = botChannels.port;
  const slackState = slack.state;
  const legacySlackConfig = slackState?.kind === "ready" ? slackState.config : null;

  const content = (
    <>
      <header style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        {embedded ? (
          <h2 style={{ ...text(18, INK, 600), margin: 0 }}>{webT("settings.channels.title")}</h2>
        ) : (
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.channels.title")}</h1>
        )}
        <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.channels.subtitle")}</p>
      </header>

      <section aria-label={webT("settings.channels.title")} data-channels-section="unified" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {PLATFORMS.map((platform) => {
          const conns = allConnections.filter((c) => c.platform === platform.id);
          const isSlack = platform.id === "slack";
          const unifiedStatus = aggregateStatus(conns);

          // Live status pill
          let pill: ReactNode;
          if (botReady && unifiedStatus !== null) {
            pill = <ChannelStatusPill status={unifiedStatus} />;
          } else if (isSlack && legacySlackConfig) {
            const meta = CHANNEL_STATUS_META[legacySlackConfig.status];
            pill = <StatusPill label={webT(meta.key)} tone={meta.tone} dot />;
          } else {
            pill = <StatusPill label={webT("settings.channels.statusNotConnected")} tone="muted" dot />;
          }

          // Active connection summary or host status note
          let summary: ReactNode = null;
          let action: ReactNode = null;

          if (botReady) {
            const hasConnections = conns.length > 0 || (isSlack && legacySlackConfig !== null);
            summary = (
              <span data-channel-summary={platform.id} style={text(12, conns.length > 0 ? MUTED : FAINT)}>
                {conns.length > 0
                  ? connectionSummaryText(platform.id, conns, webT)
                  : isSlack && legacySlackConfig
                    ? webT("settings.channels.summary.slackOne")
                    : webT("settings.channels.summary.none")}
              </span>
            );
            action = hasConnections ? (
              <button
                type="button"
                data-channel-open={platform.id}
                onClick={() => open(platform.id)}
                style={SECONDARY_BUTTON}
              >
                {webT("settings.channels.action.manage")}
              </button>
            ) : (
              <ChannelPrimaryButton
                onClick={() => open(platform.id)}
                dataAttr={{ "data-channel-open": platform.id }}
              >
                {webT("settings.channels.action.connect")}
              </ChannelPrimaryButton>
            );
          } else if (isSlack) {
            if (slackState?.kind === "ready") {
              action = (
                <button
                  type="button"
                  data-channel-open="slack"
                  onClick={() => open("slack")}
                  style={SECONDARY_BUTTON}
                >
                  {webT(legacySlackConfig ? "settings.channels.slackManage" : "settings.channels.slackSetUp")}
                </button>
              );
              summary = (
                <span data-channel-summary="slack" style={text(12, legacySlackConfig ? MUTED : FAINT)}>
                  {legacySlackConfig ? webT("settings.channels.summary.slackOne") : webT("settings.channels.summary.none")}
                </span>
              );
            } else {
              const slackNote =
                slackState === null
                  ? webT("settings.channels.slackChecking")
                  : slackState.kind === "unavailable"
                    ? webT("settings.channels.slackUnavailable")
                    : slackState.kind === "disconnected"
                      ? webT("settings.channels.slackDisconnected")
                      : slackState.message;
              summary = (
                <span data-channel-note="slack" style={text(12, FAINT)}>
                  {slackNote}
                </span>
              );
            }
          } else {
            const note =
              botState === null
                ? webT("settings.channels.checking")
                : botState.kind === "unavailable"
                  ? webT("settings.channels.hostUnavailable")
                  : botState.kind === "disconnected"
                    ? webT("settings.channels.disconnected")
                    : botState.message;
            summary = (
              <span data-channel-note={platform.id} style={text(12, FAINT)}>
                {note}
              </span>
            );
          }

          return (
            <ChannelRowCard
              key={platform.id}
              id={platform.id}
              name={webT(platform.nameKey)}
              description={webT(platform.descriptionKey)}
              pill={pill}
              summary={summary}
              action={action}
            />
          );
        })}
      </section>
      {sidecarHost.kind !== "hidden" && sidecarPort !== null ? (
        <SidecarSlotsSection
          slots={sidecarHost.kind === "ready" ? sidecarHost.slots : []}
          errorMessage={sidecarHost.kind === "error" ? sidecarHost.message : undefined}
          port={sidecarPort}
          onUpsert={botChannels.upsertSidecarSlot}
          onRemove={botChannels.removeSidecarSlot}
        />
      ) : null}
    </>
  );

  if (embedded) {
    return (
      <div
        data-settings-page="channels"
        data-channels-embedded="true"
        style={{ display: "flex", flexDirection: "column", gap: 20, minWidth: 0, width: "100%" }}
      >
        {content}
      </div>
    );
  }

  return (
    <div
      data-settings-page="channels"
      style={{
        backgroundColor: "var(--surface-well, var(--goat2-canvas, #FFFFFF))",
        display: "flex",
        flex: "1 1 0%",
        justifyContent: "center",
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 20,
          maxWidth: 720,
          padding: "28px 28px 48px",
          width: "100%",
        }}
      >
        {content}
      </div>
    </div>
  );
}

function ChannelRowCard({
  id,
  name,
  description,
  pill,
  summary,
  action,
}: {
  readonly id: MessengerPlatform;
  readonly name: string;
  readonly description: string;
  readonly pill: ReactNode;
  readonly summary: ReactNode;
  readonly action: ReactNode;
}) {
  return (
    <article aria-label={name} data-channel-card={id} style={CARD_STYLE}>
      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 14, justifyContent: "space-between" }}>
        <div style={{ alignItems: "center", display: "flex", flex: "1 1 260px", gap: 12, minWidth: 0 }}>
          <div
            style={{
              alignItems: "center",
              backgroundColor: "var(--surface-code-well, var(--goat2-surface-muted, #F3F3F3))",
              borderRadius: 10,
              display: "flex",
              flexShrink: 0,
              height: 36,
              justifyContent: "center",
              width: 36,
            }}
          >
            <ChannelPlatformLogo platform={id} size={18} />
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <h3 style={{ ...text(14, INK, 600), margin: 0 }}>{name}</h3>
            <p style={{ ...text(12, MUTED), margin: 0 }}>{description}</p>
          </div>
        </div>
        {pill}
      </div>
      <div
        style={{
          alignItems: "center",
          borderTop: `1px solid ${LINE}`,
          display: "flex",
          flexWrap: "wrap",
          gap: 12,
          justifyContent: "space-between",
          paddingTop: 10,
        }}
      >
        <div style={{ minWidth: 0 }}>{summary}</div>
        {action}
      </div>
    </article>
  );
}

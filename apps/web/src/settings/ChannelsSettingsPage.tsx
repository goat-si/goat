// Settings › Channels: Slack (built into the host, live when the host serves `slack_channel`) and
// the external sidecar connectors (Telegram, Discord), which stay read-only until hosts expose them.
// Opening Slack (`?channel=slack`) mounts the full Slack settings page wired to the host.
import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { SETTINGS_CHANNELS_PATH } from "./SettingsMode.tsx";
import { CARD_STYLE, SECONDARY_BUTTON, StatusPill, type PillTone } from "./projects/styles.tsx";
import { SlackSettingsPage } from "./SlackSettingsPage.tsx";
import { SlackLogo } from "../bot-home/BotChromeChips.tsx";
import { createSlackHostPort, type SlackHostPort, type SlackHostSnapshot, type SlackHostState } from "./slackHostAdapter.ts";
import type { SlackBotOption, SlackChannelOption, SlackConnectionStatus } from "./slackSettingsModel.ts";

export { SETTINGS_CHANNELS_PATH };

type ChannelId = "slack" | "telegram" | "discord";

const SIDECAR_CHANNELS: ReadonlyArray<{ readonly id: ChannelId; readonly name: string; readonly descriptionKey: WebTranslationKey }> = [
  { id: "telegram", name: "Telegram", descriptionKey: "settings.channels.telegramDescription" },
  { id: "discord", name: "Discord", descriptionKey: "settings.channels.discordDescription" },
];

const STATUS_COPY: Readonly<Record<SlackConnectionStatus, { readonly key: WebTranslationKey; readonly tone: PillTone }>> = {
  disabled: { key: "settings.channels.status.off", tone: "muted" },
  connecting: { key: "settings.channels.status.connecting", tone: "info" },
  connected: { key: "settings.channels.status.connected", tone: "ready" },
  reconnecting: { key: "settings.channels.status.reconnecting", tone: "warn" },
  error: { key: "settings.channels.status.error", tone: "danger" },
};

function ChannelGlyph({ id }: { readonly id: ChannelId }) {
  // Slack is the one built-in channel, shown with its own logo as in the bot's Channels row and on the phone.
  if (id === "slack") return <SlackLogo size={18} />;
  if (id === "telegram") {
    return (
      <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
        <path
          d="M21 4.5 3.5 11.2l5.8 2.1 2.2 6.2 3.3-3.5 4.7 3.2L21 4.5Z"
          fill="none"
          stroke={INK}
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path
        d="M5.5 7.5A12 12 0 0 1 18.5 7.5L20 16.5a11 11 0 0 1-5 2l-1-1.7a8 8 0 0 1-4 0L9 18.5a11 11 0 0 1-5-2l1.5-9Z"
        fill="none"
        stroke={INK}
        strokeWidth="1.5"
        strokeLinejoin="round"
      />
      <circle cx="9.5" cy="12" r="1" fill={INK} />
      <circle cx="14.5" cy="12" r="1" fill={INK} />
    </svg>
  );
}

const NO_SUBSCRIBE = () => () => {};

function connectionOf(client: HostClient | null): () => string {
  return () => client?.getSnapshot().connection ?? "closed";
}

/**
 * Slack settings from the host: loads on mount, when the connection opens and on retry; every
 * action answers with the connection's new state, which replaces the shown one.
 */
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
  // ratchet-allow react-effect-hooks -- loads Slack settings from the host when the client, its connection or a retry changes
  useEffect(() => {
    const loader = override !== undefined ? override : client ? createSlackHostPort(client) : null;
    // A port passed in answers for itself; the host's port needs an open connection.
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

function Notice({ children, tone = "muted" }: { readonly children: ReactNode; readonly tone?: "muted" | "error" }) {
  return (
    <div
      role="status"
      data-slack-host-notice=""
      style={{
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 10,
        padding: "10px 14px",
        ...text(12, tone === "error" ? "var(--goat2-danger, #D83A3A)" : MUTED),
      }}
    >
      {children}
    </div>
  );
}

function SlackChannelPage({
  slack,
  availableBots,
  availableChannels,
  onBack,
}: {
  readonly slack: ReturnType<typeof useSlackHost>;
  readonly availableBots?: ReadonlyArray<SlackBotOption> | undefined;
  readonly availableChannels?: ReadonlyArray<SlackChannelOption> | undefined;
  readonly onBack: () => void;
}) {
  const webT = useWebT();
  const { state, port, apply, retry } = slack;
  const back = (
    <button type="button" data-channels-back="" onClick={onBack} style={{ ...SECONDARY_BUTTON, alignSelf: "flex-start" }}>
      {webT("settings.channels.back")}
    </button>
  );
  if (state === null || port === null || state.kind !== "ready") {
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
      <div data-settings-page="channels" data-channel-detail="slack" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 14, padding: "28px 36px 48px", minWidth: 0 }}>
        {back}
        <Notice tone={state?.kind === "error" ? "error" : "muted"}>{message}</Notice>
        {state !== null && state.kind !== "unavailable" ? (
          <button type="button" onClick={retry} style={{ ...SECONDARY_BUTTON, alignSelf: "flex-start" }}>
            {webT("settings.channels.retry")}
          </button>
        ) : null}
      </div>
    );
  }
  return (
    <div data-channel-detail="slack" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
      <div style={{ padding: "16px 36px 0" }}>{back}</div>
      <SlackSettingsPage
        config={state.config}
        linkedUsers={state.linkedUsers}
        {...(availableBots !== undefined ? { availableBots } : {})}
        {...(availableChannels !== undefined ? { availableChannels } : {})}
        onListChannels={(connectionId) => port.listChannels(connectionId)}
        onRetryLoad={retry}
        onSave={async (payload) => apply(await port.save(payload))}
        onTestPing={async (connectionId) => {
          const answer = await port.testPing(connectionId);
          apply(answer.snapshot);
          return answer.ping;
        }}
        onReconnect={async (connectionId) => apply(await port.reconnect(connectionId))}
        onDisconnect={async (connectionId) => apply(await port.disconnect(connectionId))}
        onGenerateLinkCode={async (connectionId) => {
          const answer = await port.generateLinkCode(connectionId);
          apply(answer.snapshot);
          return answer.code;
        }}
        onUnlinkUser={async (connectionId, slackUserId) => apply(await port.unlinkUser(connectionId, slackUserId))}
        onSaveToolOptIns={async (connectionId, optIns) => apply(await port.saveToolOptIns(connectionId, optIns))}
        onSaveUserToken={async (_connectionId, token) => {
          if (state.config !== null) apply(await port.saveUserToken(state.config, token));
        }}
      />
    </div>
  );
}

export interface ChannelsSettingsMainProps {
  /** `slack` shows the Slack settings page; anything else the overview. */
  readonly channel?: string | null | undefined;
  readonly onOpenChannel?: ((channel: "slack" | null) => void) | undefined;
  readonly availableBots?: ReadonlyArray<SlackBotOption> | undefined;
  /** Channels for the picker once the host lists them; without, Slack settings take channel IDs by hand. */
  readonly availableChannels?: ReadonlyArray<SlackChannelOption> | undefined;
  /** Test seam: a Slack port in place of the host client's ([createSlackHostPort]). */
  readonly slackPort?: SlackHostPort | null | undefined;
  /** When embedded inside SettingsPageShell (Bots & Channels), omit outer page padding/centering so edges align 1:1. */
  readonly embedded?: boolean | undefined;
}

export function ChannelsSettingsMain({ channel = null, onOpenChannel, availableBots, availableChannels, slackPort, embedded = false }: ChannelsSettingsMainProps) {
  const webT = useWebT();
  const slack = useSlackHost(slackPort);
  const [localChannel, setLocalChannel] = useState<"slack" | null>(null);
  const open = (next: "slack" | null) => (onOpenChannel ? onOpenChannel(next) : setLocalChannel(next));
  const shown = onOpenChannel ? channel : localChannel;

  if (shown === "slack") {
    return <SlackChannelPage slack={slack} availableBots={availableBots} availableChannels={availableChannels} onBack={() => open(null)} />;
  }

  const slackState = slack.state;
  const slackConfig = slackState?.kind === "ready" ? slackState.config : null;
  const slackStatus = slackConfig ? STATUS_COPY[slackConfig.status] : null;
  const slackLine =
    slackState === null
      ? webT("settings.channels.slackChecking")
      : slackState.kind === "unavailable"
        ? webT("settings.channels.slackUnavailable")
        : slackState.kind === "disconnected"
          ? webT("settings.channels.slackDisconnected")
          : slackState.kind === "error"
            ? slackState.message
            : null;

  const content = (
    <>
        <header style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.channels.title")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.channels.subtitle")}</p>
        </header>

        <section aria-labelledby="channels-section-builtin" data-channels-section="builtin" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <h2 id="channels-section-builtin" style={{ ...text(13, INK, 600), margin: 0 }}>
              {webT("settings.channels.builtInHeading")}
            </h2>
            <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.channels.builtInDescription")}</p>
          </div>
          <ChannelCard
            id="slack"
            name="Slack"
            description={webT("settings.channels.slackDescription")}
            pill={
              slackStatus ? (
                <StatusPill label={webT(slackStatus.key)} tone={slackStatus.tone} dot />
              ) : (
                <StatusPill label={webT("settings.channels.statusNotConnected")} tone="muted" dot />
              )
            }
            footer={
              slackState?.kind === "ready" ? (
                <button type="button" data-channel-open="slack" onClick={() => open("slack")} style={SECONDARY_BUTTON}>
                  {webT(slackConfig ? "settings.channels.slackManage" : "settings.channels.slackSetUp")}
                </button>
              ) : (
                <span data-channel-note="slack" style={text(12, FAINT)}>
                  {slackLine}
                </span>
              )
            }
          />
        </section>

        <section aria-labelledby="channels-section-sidecars" data-channels-section="sidecars" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <h2 id="channels-section-sidecars" style={{ ...text(13, INK, 600), margin: 0 }}>
              {webT("settings.channels.externalSidecarsHeading")}
            </h2>
            <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.channels.externalSidecarsDescription")}</p>
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            {SIDECAR_CHANNELS.map((sidecar) => (
              <ChannelCard
                key={sidecar.id}
                id={sidecar.id}
                name={sidecar.name}
                description={webT(sidecar.descriptionKey)}
                pill={<StatusPill label={webT("settings.channels.statusNotConnected")} tone="muted" dot />}
                footer={<span style={text(12, FAINT)}>{webT("settings.channels.hostUnavailable")}</span>}
              />
            ))}
          </div>
        </section>
    </>
  );

  if (embedded) {
    return (
      <div
        data-settings-page="channels"
        data-channels-embedded="true"
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 20,
          minWidth: 0,
          width: "100%",
        }}
      >
        {content}
      </div>
    );
  }

  return (
    <div
      data-settings-page="channels"
      style={{
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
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

function ChannelCard({
  id,
  name,
  description,
  pill,
  footer,
}: {
  readonly id: ChannelId;
  readonly name: string;
  readonly description: string;
  readonly pill: ReactNode;
  readonly footer: ReactNode;
}) {
  return (
    <article aria-label={name} data-channel-card={id} style={CARD_STYLE}>
      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 14, justifyContent: "space-between" }}>
        <div style={{ alignItems: "center", display: "flex", flex: "1 1 260px", gap: 12, minWidth: 0 }}>
          <div
            style={{
              alignItems: "center",
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              borderRadius: 10,
              display: "flex",
              flexShrink: 0,
              height: 36,
              justifyContent: "center",
              width: 36,
            }}
          >
            <ChannelGlyph id={id} />
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <h3 style={{ ...text(14, INK, 600), margin: 0 }}>{name}</h3>
            <p style={{ ...text(12, MUTED), margin: 0 }}>{description}</p>
          </div>
        </div>
        {pill}
      </div>
      <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 10 }}>{footer}</div>
    </article>
  );
}


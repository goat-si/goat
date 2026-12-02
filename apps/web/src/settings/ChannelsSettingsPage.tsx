// Settings › Channels: overview of external messaging connectors (Slack live; Telegram and Discord coming soon)
// with breadcrumb drill-in to Settings › Channels › Slack.
import { useEffect, useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { DotMark, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import type { Dot } from "../providers/view.ts";
import { CARD_STYLE } from "./projects/styles.tsx";
import { SETTINGS_CHANNELS_PATH, SETTINGS_SLACK_PATH } from "./SettingsMode.tsx";
import { createHostSlackSettingsClient, type SlackSettingsHostAdapter } from "./slackHostAdapter.ts";
import { STATUS_META, type SlackConnectionConfig } from "./slackSettingsModel.ts";
import { SlackSettingsMain } from "./SlackSettingsPage.tsx";

export { SETTINGS_CHANNELS_PATH, SETTINGS_SLACK_PATH };

export type ChannelSubpage = "slack" | null;

type ChannelId = "slack" | "telegram" | "discord";

interface ChannelDescriptor {
  readonly id: ChannelId;
  readonly name: string;
  readonly descriptionKey: WebTranslationKey;
  readonly configurable: boolean;
}

const CHANNELS: ReadonlyArray<ChannelDescriptor> = [
  { id: "slack", name: "Slack", descriptionKey: "settings.channels.slackDescription", configurable: true },
  { id: "telegram", name: "Telegram", descriptionKey: "settings.channels.telegramDescription", configurable: false },
  { id: "discord", name: "Discord", descriptionKey: "settings.channels.discordDescription", configurable: false },
];

const NOOP_SUBSCRIBE = () => () => {};

const CHANNELS_SCOPED_STYLES = `
[data-settings-page="channels"] :is(button, a):focus-visible {
  outline: 2px solid var(--goat2-focus-ring, #2F6FED) !important;
  outline-offset: 2px !important;
}
[data-settings-page="channels"] button:hover:not(:disabled) {
  background-color: var(--goat2-surface-hover, color-mix(in srgb, var(--goat2-ink, currentColor) 6%, transparent));
}`;

function ChannelGlyph({ id }: { readonly id: ChannelId }) {
  if (id === "slack") {
    return (
      <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
        <path
          d="M8.5 3.5v17M15.5 3.5v17M3.5 8.5h17M3.5 15.5h17"
          fill="none"
          stroke={INK}
          strokeWidth="1.6"
          strokeLinecap="round"
        />
      </svg>
    );
  }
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

function ChannelStatusBadge({ label, dot }: { readonly label: string; readonly dot: Dot }) {
  return (
    <span
      data-channel-status=""
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 6,
        backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 999,
        padding: "2px 10px",
        ...text(12, dot === "red" ? "var(--goat2-danger, #D83A3A)" : INK, 500),
        whiteSpace: "nowrap",
      }}
    >
      <DotMark dot={dot} />
      {label}
    </span>
  );
}

function ChannelsSlackBreadcrumb({ onBack }: { readonly onBack: () => void }) {
  const webT = useWebT();
  return (
    <nav
      aria-label={webT("settings.channels.breadcrumbAria")}
      data-channels-breadcrumb=""
      style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}
    >
      <span style={text(13, MUTED)}>{webT("settings.channels.breadcrumbSettings")}</span>
      <span aria-hidden="true" style={text(13, FAINT)}>
        ›
      </span>
      <button
        type="button"
        data-channels-breadcrumb-back=""
        onClick={onBack}
        style={{
          all: "unset",
          borderRadius: 6,
          cursor: "pointer",
          padding: "2px 4px",
          marginInline: -4,
          ...text(13, MUTED, 500),
        }}
      >
        {webT("settings.channels.breadcrumbChannels")}
      </button>
      <span aria-hidden="true" style={text(13, FAINT)}>
        ›
      </span>
      <span aria-current="page" style={text(13, INK, 600)}>
        {webT("settings.slack.title")}
      </span>
    </nav>
  );
}

export interface ChannelsSettingsMainProps {
  readonly channel?: ChannelSubpage | undefined;
  readonly onChannelChange?: ((channel: ChannelSubpage) => void) | undefined;
  readonly slackAdapter?: SlackSettingsHostAdapter | undefined;
}

export function ChannelsSettingsMain({
  channel,
  onChannelChange,
  slackAdapter,
}: ChannelsSettingsMainProps) {
  const webT = useWebT();
  const hostClient = useOptionalHostClient();
  const hostConnection = useSyncExternalStore(
    hostClient ? hostClient.subscribe : NOOP_SUBSCRIBE,
    () => (hostClient ? hostClient.getSnapshot().connection : "none"),
    () => "none",
  );

  const [localChannel, setLocalChannel] = useState<ChannelSubpage>(null);
  const [slackConnection, setSlackConnection] = useState<SlackConnectionConfig | null>(null);

  const activeChannel: ChannelSubpage = channel !== undefined ? channel : localChannel;
  const selectChannel = (next: ChannelSubpage) => {
    setLocalChannel(next);
    onChannelChange?.(next);
  };

  // oxlint-disable-next-line goat/react-effect-budget -- fetches live Slack summary status from HostClient when Channels overview is visible
  useEffect(() => {
    if (activeChannel !== null) return;
    if (!slackAdapter && hostConnection !== "open") return;
    let active = true;
    const adapter = slackAdapter ?? createHostSlackSettingsClient(hostClient);
    void adapter
      .getSettings()
      .then((res) => {
        if (!active) return;
        if (res.ok) setSlackConnection(res.connection);
      })
      .catch(() => {
        // Keep last known status when overview probe fails; drill-in surfaces full diagnostics.
      });
    return () => {
      active = false;
    };
  }, [activeChannel, slackAdapter, hostClient, hostConnection]);

  if (activeChannel === "slack") {
    return (
      <SlackSettingsMain
        adapter={slackAdapter}
        onConnectionUpdated={(conn) => setSlackConnection(conn)}
        headerLead={<ChannelsSlackBreadcrumb onBack={() => selectChannel(null)} />}
      />
    );
  }

  const slackConfigured =
    slackConnection !== null && (slackConnection.hasAppToken || slackConnection.hasBotToken);
  const slackStatusMeta = slackConfigured && slackConnection ? STATUS_META[slackConnection.status] : null;
  const slackStatusLabel = slackStatusMeta
    ? webT(slackStatusMeta.labelKey)
    : webT("settings.channels.statusNotConfigured");
  const slackStatusDot: Dot = slackStatusMeta ? slackStatusMeta.dot : "grey";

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
      <style>{CHANNELS_SCOPED_STYLES}</style>
      <div
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 18,
          maxWidth: 1180,
          padding: "28px 36px 48px",
          width: "100%",
        }}
      >
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0, textWrap: "balance" }}>
            {webT("settings.channels.title")}
          </h1>
          <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
            {webT("settings.channels.subtitle")}
          </p>
        </header>

        <div
          role="status"
          data-channels-readonly-note=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-border, #ECECEC)",
            borderRadius: 10,
            padding: "10px 14px",
            ...text(12, MUTED),
          }}
        >
          {webT("settings.channels.overviewNote")}
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          {CHANNELS.map((item) => (
            <section
              key={item.id}
              aria-label={item.name}
              data-channel-card={item.id}
              style={CARD_STYLE}
            >
              <div
                style={{
                  alignItems: "center",
                  display: "flex",
                  flexWrap: "wrap",
                  gap: 14,
                  justifyContent: "space-between",
                }}
              >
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
                    <ChannelGlyph id={item.id} />
                  </div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{item.name}</h2>
                    <p style={{ ...text(12, MUTED), margin: 0 }}>{webT(item.descriptionKey)}</p>
                  </div>
                </div>
                {item.configurable ? (
                  <ChannelStatusBadge label={slackStatusLabel} dot={slackStatusDot} />
                ) : (
                  <ChannelStatusBadge label={webT("settings.channels.statusComingSoon")} dot="grey" />
                )}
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
                {item.configurable ? (
                  <>
                    <span style={text(12, MUTED)}>
                      {slackConnection?.teamId
                        ? webT("settings.channels.slackWorkspaceSummary", { teamId: slackConnection.teamId })
                        : webT("settings.channels.slackReadySummary")}
                    </span>
                    <button
                      type="button"
                      data-channel-configure="slack"
                      aria-label={webT("settings.channels.configureSlackAria")}
                      onClick={() => selectChannel("slack")}
                      style={{
                        all: "unset",
                        alignItems: "center",
                        borderRadius: 8,
                        boxShadow: "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset",
                        boxSizing: "border-box",
                        cursor: "pointer",
                        display: "inline-flex",
                        flexShrink: 0,
                        gap: 6,
                        height: 28,
                        paddingInline: 12,
                        ...text(13, INK, 500),
                      }}
                    >
                      {webT("settings.channels.configureAction")}
                    </button>
                  </>
                ) : (
                  <span style={text(12, FAINT)}>{webT("settings.channels.hostUnavailable")}</span>
                )}
              </div>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
}

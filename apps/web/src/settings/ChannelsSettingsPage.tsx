// Settings › Channels: read-only overview of external messaging connectors (Slack, Telegram, Discord)
// until the host bot runtime exposes live channel configuration commands.
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { SETTINGS_CHANNELS_PATH } from "./SettingsMode.tsx";
import { CARD_STYLE, StatusPill } from "./projects/styles.tsx";

export { SETTINGS_CHANNELS_PATH };

type ChannelId = "slack" | "telegram" | "discord";

interface ChannelDescriptor {
  readonly id: ChannelId;
  readonly name: string;
  readonly descriptionKey: WebTranslationKey;
}

const CHANNELS: ReadonlyArray<ChannelDescriptor> = [
  { id: "slack", name: "Slack", descriptionKey: "settings.channels.slackDescription" },
  { id: "telegram", name: "Telegram", descriptionKey: "settings.channels.telegramDescription" },
  { id: "discord", name: "Discord", descriptionKey: "settings.channels.discordDescription" },
];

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

export function ChannelsSettingsMain() {
  const webT = useWebT();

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
          gap: 18,
          maxWidth: 1180,
          padding: "28px 36px 48px",
          width: "100%",
        }}
      >
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.channels.title")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.channels.subtitle")}</p>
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
          {CHANNELS.map((channel) => (
            <section
              key={channel.id}
              aria-label={channel.name}
              data-channel-card={channel.id}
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
                    <ChannelGlyph id={channel.id} />
                  </div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{channel.name}</h2>
                    <p style={{ ...text(12, MUTED), margin: 0 }}>{webT(channel.descriptionKey)}</p>
                  </div>
                </div>
                <StatusPill label={webT("settings.channels.statusNotConnected")} tone="muted" dot />
              </div>

              <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 10 }}>
                <span style={text(12, FAINT)}>{webT("settings.channels.hostUnavailable")}</span>
              </div>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
}

// Settings › Channels: read-only overview of built-in (Slack) and external sidecar messaging connectors
// (Telegram, Discord) until the host bot runtime exposes live channel configuration commands.
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { SETTINGS_CHANNELS_PATH } from "./SettingsMode.tsx";
import { CARD_STYLE, StatusPill } from "./projects/styles.tsx";

export { SETTINGS_CHANNELS_PATH };

type ChannelId = "slack" | "telegram" | "discord";
type ChannelSectionId = "builtin" | "sidecars";

interface ChannelDescriptor {
  readonly id: ChannelId;
  readonly name: string;
  readonly descriptionKey: WebTranslationKey;
}

interface ChannelSectionDescriptor {
  readonly id: ChannelSectionId;
  readonly headingKey: WebTranslationKey;
  readonly descriptionKey: WebTranslationKey;
  readonly channels: ReadonlyArray<ChannelDescriptor>;
}

const CHANNEL_SECTIONS: ReadonlyArray<ChannelSectionDescriptor> = [
  {
    id: "builtin",
    headingKey: "settings.channels.builtInHeading",
    descriptionKey: "settings.channels.builtInDescription",
    channels: [
      { id: "slack", name: "Slack", descriptionKey: "settings.channels.slackDescription" },
    ],
  },
  {
    id: "sidecars",
    headingKey: "settings.channels.externalSidecarsHeading",
    descriptionKey: "settings.channels.externalSidecarsDescription",
    channels: [
      { id: "telegram", name: "Telegram", descriptionKey: "settings.channels.telegramDescription" },
      { id: "discord", name: "Discord", descriptionKey: "settings.channels.discordDescription" },
    ],
  },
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
          gap: 20,
          maxWidth: 1180,
          padding: "28px 36px 48px",
          width: "100%",
        }}
      >
        <header style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 10 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.channels.title")}</h1>
            <span
              data-channels-planned-badge=""
              style={{
                alignItems: "center",
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                border: "1px solid var(--goat2-border, #ECECEC)",
                borderRadius: 999,
                display: "inline-flex",
                padding: "2px 9px",
                ...text(11, MUTED, 500),
              }}
            >
              {webT("settings.channels.plannedBadge")}
            </span>
          </div>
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

        <div style={{ display: "flex", flexDirection: "column", gap: 22 }}>
          {CHANNEL_SECTIONS.map((section) => (
            <section
              key={section.id}
              aria-labelledby={`channels-section-${section.id}`}
              data-channels-section={section.id}
              style={{ display: "flex", flexDirection: "column", gap: 10 }}
            >
              <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                <h2
                  id={`channels-section-${section.id}`}
                  style={{ ...text(13, INK, 600), margin: 0 }}
                >
                  {webT(section.headingKey)}
                </h2>
                <p style={{ ...text(12, MUTED), margin: 0 }}>{webT(section.descriptionKey)}</p>
              </div>

              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                {section.channels.map((channel) => (
                  <article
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
                          <h3 style={{ ...text(14, INK, 600), margin: 0 }}>{channel.name}</h3>
                          <p style={{ ...text(12, MUTED), margin: 0 }}>{webT(channel.descriptionKey)}</p>
                        </div>
                      </div>
                      <StatusPill label={webT("settings.channels.statusNotConnected")} tone="muted" dot />
                    </div>

                    <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 10 }}>
                      <span style={text(12, FAINT)}>{webT("settings.channels.hostUnavailable")}</span>
                    </div>
                  </article>
                ))}
              </div>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
}

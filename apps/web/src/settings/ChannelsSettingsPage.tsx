// Settings › Channels: messaging connector overview and routing controls for Slack, Telegram, and Discord.
import { useState, useSyncExternalStore } from "react";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { SETTINGS_CHANNELS_PATH } from "./SettingsMode.tsx";
import {
  CARD_STYLE,
  INPUT_STYLE,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  StatusPill,
  SUBTLE_BOX_STYLE,
  type PillTone,
} from "./projects/styles.tsx";

export { SETTINGS_CHANNELS_PATH };

export type ChannelId = "slack" | "telegram" | "discord";
export type ChannelRoutingMode = "mentions" | "all" | "dm_only";
export type ChannelBotMode = "main" | "auto";

export interface ChannelConfig {
  readonly enabled: boolean;
  readonly target: string;
  readonly routing: ChannelRoutingMode;
  readonly botMode: ChannelBotMode;
  readonly forwardAlerts: boolean;
}

type ChannelsState = Readonly<Record<ChannelId, ChannelConfig>>;

const STORAGE_KEY = "goat2:channels.settings.v1";

const DEFAULT_CHANNEL: ChannelConfig = {
  enabled: false,
  target: "",
  routing: "mentions",
  botMode: "main",
  forwardAlerts: true,
};

const DEFAULT_STATE: ChannelsState = {
  slack: { ...DEFAULT_CHANNEL },
  telegram: { ...DEFAULT_CHANNEL },
  discord: { ...DEFAULT_CHANNEL },
};

function parseConfig(raw: unknown): ChannelConfig {
  if (typeof raw !== "object" || raw === null) return { ...DEFAULT_CHANNEL };
  const rec = raw as Record<string, unknown>;
  const routing: ChannelRoutingMode =
    rec.routing === "all" || rec.routing === "dm_only" ? rec.routing : "mentions";
  const botMode: ChannelBotMode = rec.botMode === "auto" ? "auto" : "main";
  return {
    enabled: typeof rec.enabled === "boolean" ? rec.enabled : false,
    target: typeof rec.target === "string" ? rec.target : "",
    routing,
    botMode,
    forwardAlerts: typeof rec.forwardAlerts === "boolean" ? rec.forwardAlerts : true,
  };
}

function loadState(): ChannelsState {
  if (typeof localStorage === "undefined") return DEFAULT_STATE;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_STATE;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return DEFAULT_STATE;
    const rec = parsed as Record<string, unknown>;
    return {
      slack: parseConfig(rec.slack),
      telegram: parseConfig(rec.telegram),
      discord: parseConfig(rec.discord),
    };
  } catch {
    return DEFAULT_STATE;
  }
}

class ChannelsSettingsStore {
  private state: ChannelsState = loadState();
  private listeners = new Set<() => void>();

  get = (): ChannelsState => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  updateChannel(id: ChannelId, patch: Partial<ChannelConfig>): void {
    this.state = {
      ...this.state,
      [id]: {
        ...this.state[id],
        ...patch,
      },
    };
    this.persist();
  }

  resetChannel(id: ChannelId): void {
    this.state = {
      ...this.state,
      [id]: { ...DEFAULT_CHANNEL },
    };
    this.persist();
  }

  private persist(): void {
    try {
      if (typeof localStorage !== "undefined") {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(this.state));
      }
    } catch {
      // Keep in-memory state when storage is unavailable.
    }
    for (const listener of this.listeners) listener();
  }
}

const channelsStore = new ChannelsSettingsStore();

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

function statusMeta(config: ChannelConfig): {
  readonly tone: PillTone;
  readonly key: WebTranslationKey;
} {
  if (config.enabled && config.target.trim().length > 0) {
    return { tone: "ready", key: "settings.channels.statusConnected" };
  }
  if (config.enabled) {
    return { tone: "info", key: "settings.channels.statusConfigured" };
  }
  return { tone: "muted", key: "settings.channels.statusOff" };
}

function routingLabelKey(mode: ChannelRoutingMode): WebTranslationKey {
  if (mode === "all") return "settings.channels.routingAll";
  if (mode === "dm_only") return "settings.channels.routingDmOnly";
  return "settings.channels.routingMentions";
}

export function ChannelsSettingsMain() {
  const webT = useWebT();
  const state = useSyncExternalStore(channelsStore.subscribe, channelsStore.get, channelsStore.get);
  const [expandedId, setExpandedId] = useState<ChannelId | null>(null);

  const activeCount = CHANNELS.filter((ch) => state[ch.id].enabled).length;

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
        <header
          style={{
            alignItems: "flex-start",
            display: "flex",
            flexWrap: "wrap",
            gap: 12,
            justifyContent: "space-between",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.channels.title")}</h1>
            <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.channels.subtitle")}</p>
          </div>
          <span
            style={{
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: 999,
              fontVariantNumeric: "tabular-nums",
              padding: "4px 10px",
              ...text(12, MUTED, 500),
            }}
          >
            {webT("settings.channels.activeCount", { active: activeCount, total: CHANNELS.length })}
          </span>
        </header>

        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          {CHANNELS.map((channel) => {
            const config = state[channel.id];
            const badge = statusMeta(config);
            const isOpen = expandedId === channel.id;
            const botLabel =
              config.botMode === "auto"
                ? webT("settings.channels.botAuto")
                : webT("settings.channels.botMain");

            return (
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
                      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
                        <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{channel.name}</h2>
                        <StatusPill label={webT(badge.key)} tone={badge.tone} dot />
                      </div>
                      <p style={{ ...text(12, MUTED), margin: 0 }}>{webT(channel.descriptionKey)}</p>
                    </div>
                  </div>

                  <div style={{ alignItems: "center", display: "flex", flexShrink: 0, gap: 10 }}>
                    <button
                      type="button"
                      aria-expanded={isOpen}
                      onClick={() => setExpandedId(isOpen ? null : channel.id)}
                      style={SECONDARY_BUTTON}
                    >
                      {isOpen ? webT("settings.channels.done") : webT("settings.channels.configure")}
                    </button>
                    <Toggle
                      label={channel.name}
                      on={config.enabled}
                      onChange={(next) => channelsStore.updateChannel(channel.id, { enabled: next })}
                    />
                  </div>
                </div>

                <div
                  style={{
                    alignItems: "center",
                    borderTop: `1px solid ${LINE}`,
                    display: "flex",
                    flexWrap: "wrap",
                    gap: 16,
                    paddingTop: 10,
                  }}
                >
                  <span style={text(12, MUTED)}>
                    <span style={{ color: FAINT }}>{webT("settings.channels.routingLabel")}: </span>
                    {webT(routingLabelKey(config.routing))}
                  </span>
                  <span style={text(12, MUTED)}>
                    <span style={{ color: FAINT }}>{webT("settings.channels.botLabel")}: </span>
                    {botLabel}
                  </span>
                  {config.target.trim().length > 0 ? (
                    <span style={text(12, INK, 500)}>{config.target.trim()}</span>
                  ) : null}
                </div>

                {isOpen ? (
                  <div data-channel-config={channel.id} style={SUBTLE_BOX_STYLE}>
                    <div
                      style={{
                        display: "grid",
                        gap: 12,
                        gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))",
                      }}
                    >
                      <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                        <span style={text(12, INK, 500)}>{webT("settings.channels.targetLabel")}</span>
                        <input
                          aria-label={`${channel.name} ${webT("settings.channels.targetLabel")}`}
                          value={config.target}
                          placeholder={webT("settings.channels.targetPlaceholder")}
                          onChange={(e) =>
                            channelsStore.updateChannel(channel.id, { target: e.target.value })
                          }
                          style={INPUT_STYLE}
                        />
                      </label>

                      <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                        <span style={text(12, INK, 500)}>{webT("settings.channels.routingLabel")}</span>
                        <select
                          aria-label={`${channel.name} ${webT("settings.channels.routingLabel")}`}
                          value={config.routing}
                          onChange={(e) => {
                            const val = e.target.value;
                            const next: ChannelRoutingMode =
                              val === "all" || val === "dm_only" ? val : "mentions";
                            channelsStore.updateChannel(channel.id, { routing: next });
                          }}
                          style={{ ...SELECT_STYLE, padding: "6px 9px" }}
                        >
                          <option value="mentions">{webT("settings.channels.routingMentions")}</option>
                          <option value="all">{webT("settings.channels.routingAll")}</option>
                          <option value="dm_only">{webT("settings.channels.routingDmOnly")}</option>
                        </select>
                      </label>

                      <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                        <span style={text(12, INK, 500)}>{webT("settings.channels.botLabel")}</span>
                        <select
                          aria-label={`${channel.name} ${webT("settings.channels.botLabel")}`}
                          value={config.botMode}
                          onChange={(e) => {
                            const next: ChannelBotMode = e.target.value === "auto" ? "auto" : "main";
                            channelsStore.updateChannel(channel.id, { botMode: next });
                          }}
                          style={{ ...SELECT_STYLE, padding: "6px 9px" }}
                        >
                          <option value="main">{webT("settings.channels.botMain")}</option>
                          <option value="auto">{webT("settings.channels.botAuto")}</option>
                        </select>
                      </label>
                    </div>

                    <div
                      style={{
                        alignItems: "center",
                        display: "flex",
                        flexWrap: "wrap",
                        gap: 12,
                        justifyContent: "space-between",
                        paddingTop: 4,
                      }}
                    >
                      <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
                        <Toggle
                          label={`${channel.name} ${webT("settings.channels.alertsToggle")}`}
                          on={config.forwardAlerts}
                          onChange={(next) =>
                            channelsStore.updateChannel(channel.id, { forwardAlerts: next })
                          }
                        />
                        <span style={text(12, MUTED)}>{webT("settings.channels.alertsToggle")}</span>
                      </div>
                      <button
                        type="button"
                        onClick={() => channelsStore.resetChannel(channel.id)}
                        style={SECONDARY_BUTTON}
                      >
                        {webT("settings.channels.reset")}
                      </button>
                    </div>
                  </div>
                ) : null}
              </section>
            );
          })}
        </div>
      </div>
    </div>
  );
}

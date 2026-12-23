// The Slack or Discord channels the main bot reads for its proactive messages: one row each, with who added it, and the
// four changes a person can make. Each change is the exact reverse of another, like in the chat with the bot.
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import type { ProactiveBotSettings, ProactiveSourcesSettings, ProactiveWatchedChannel } from "@goat2/contracts-rs";
import { parseCsvTokens, type ProactiveSettingsChange } from "../../bot-home/proactiveClient.ts";
import { HintTooltip } from "../../HintTooltip.tsx";
import { useWebT } from "../../i18n/index.ts";
import { Button } from "../../providers/ui.tsx";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

export type ChannelSource = "slack" | "discord";

interface Removed {
  readonly id: string;
  readonly label: string;
  readonly details: ProactiveWatchedChannel | undefined;
  readonly muted: boolean;
}

const channelKey = (source: ChannelSource, id: string) => `${source}:${id}`;
const listOf = (sources: ProactiveSourcesSettings, source: ChannelSource) =>
  source === "slack" ? sources.slackChannelIds : sources.discordChannelIds;

/** The sources with another list of ids for one platform. */
function withIds(sources: ProactiveSourcesSettings, source: ChannelSource, ids: string[]): ProactiveSourcesSettings {
  return source === "slack" ? { ...sources, slackChannelIds: ids } : { ...sources, discordChannelIds: ids };
}

function detailsOf(sources: ProactiveSourcesSettings, source: ChannelSource, id: string) {
  return sources.channels?.find((channel) => channel.source === source && channel.id === id);
}

/** Whether a muted entry has a row in one of the lists, where it can be unmuted. */
export function isListedChannel(sources: ProactiveSourcesSettings, key: string): boolean {
  return (["slack", "discord"] as const).some((source) => listOf(sources, source).some((id) => channelKey(source, id) === key));
}

export function addChannels(source: ChannelSource, ids: readonly string[]): ProactiveSettingsChange {
  return (latest) => {
    const listed = listOf(latest.sources, source);
    const next = withIds(latest.sources, source, [...new Set([...listed, ...ids])]);
    // The first channel turns its source on. With others on the list the person's switch stays as it is.
    const on = listed.length === 0 && ids.length > 0;
    const keys = new Set(ids.map((id) => channelKey(source, id)));
    return {
      ...latest,
      mutedChannels: latest.mutedChannels.filter((key) => !keys.has(key)),
      sources: { ...next, ...(on ? (source === "slack" ? { slackEnabled: true } : { discordEnabled: true }) : {}) },
    };
  };
}

function removeChannel(source: ChannelSource, id: string): ProactiveSettingsChange {
  return (latest) => ({
    ...latest,
    mutedChannels: latest.mutedChannels.filter((key) => key !== channelKey(source, id)),
    sources: withIds(latest.sources, source, listOf(latest.sources, source).filter((listed) => listed !== id)),
  });
}

function putBack(source: ChannelSource, removed: Removed): ProactiveSettingsChange {
  return (latest) => {
    if (listOf(latest.sources, source).includes(removed.id)) return latest;
    const sources = withIds(latest.sources, source, [...listOf(latest.sources, source), removed.id]);
    const key = channelKey(source, removed.id);
    return {
      ...latest,
      mutedChannels: removed.muted ? [...latest.mutedChannels, key] : latest.mutedChannels,
      sources: removed.details ? { ...sources, channels: [...(sources.channels ?? []), removed.details] } : sources,
    };
  };
}

function setMuted(source: ChannelSource, id: string, muted: boolean): ProactiveSettingsChange {
  return (latest) => {
    const others = latest.mutedChannels.filter((key) => key !== channelKey(source, id));
    return { ...latest, mutedChannels: muted ? [...others, channelKey(source, id)] : others };
  };
}

export function ProactiveChannelList({ source, settings, disabled, inputStyle, onChange }: {
  readonly source: ChannelSource;
  readonly settings: ProactiveBotSettings;
  readonly disabled: boolean;
  readonly inputStyle: CSSProperties;
  /** Saves a change; false when it was not saved. */
  readonly onChange: (change: ProactiveSettingsChange) => Promise<boolean>;
}): ReactNode {
  const tr = useWebT();
  const imeForm = useImeSafeFormProps();
  const [draft, setDraft] = useState("");
  const [removed, setRemoved] = useState<Removed | null>(null);
  const ids = listOf(settings.sources, source);
  const undoRow = useRef<HTMLDivElement>(null);
  // Undo belongs to this one removal. Once the channel is listed again, from anywhere, it is over: a later
  // removal in the chat must not bring this one's details back.
  const back = removed !== null && ids.includes(removed.id);
  if (back) setRemoved(null);
  const undo = back ? null : removed;
  const undoId = undo?.id;
  // The button that was pressed is gone with its row. Keyboard focus goes on to Undo.
  useEffect(() => {
    if (undoId !== undefined && !disabled) undoRow.current?.querySelector("button")?.focus();
  }, [undoId, disabled]);
  const added = parseCsvTokens(draft);

  const submit = async () => {
    if (disabled || added.length === 0) return;
    // What was typed stays when it could not be saved.
    if (await onChange(addChannels(source, added))) setDraft("");
  };

  return (
    <div data-proactive-channels={source} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      {ids.length > 0 ? (
        <ul style={{ display: "flex", flexDirection: "column", gap: 6, listStyle: "none", margin: 0, padding: 0 }}>
          {ids.map((id) => {
            const details = detailsOf(settings.sources, source, id);
            const label = details?.name ? `#${details.name}` : id;
            const muted = settings.mutedChannels.includes(channelKey(source, id));
            const notes = [
              ...(details?.addedBy === "bot" ? [tr("settings.bot.proactive.channels.addedByBot")] : []),
              ...(muted ? [tr("settings.bot.proactive.channels.muted")] : []),
            ];
            return (
              <li key={id} data-proactive-channel={id} style={{ alignItems: "center", display: "flex", gap: 8, minHeight: 28 }}>
                <span style={{ alignItems: "baseline", display: "flex", flex: "1 1 auto", gap: 8, minWidth: 0 }}>
                  <HintTooltip label={details?.name ? id : undefined} describe>
                    <span style={{ color: muted ? "var(--fg-muted)" : "var(--fg-primary)", fontSize: 13, lineHeight: "18px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {label}
                    </span>
                  </HintTooltip>
                  {notes.length > 0 ? (
                    <span style={{ color: "var(--fg-muted)", flexShrink: 0, fontSize: 12, lineHeight: "17px" }}>{notes.join(" · ")}</span>
                  ) : null}
                </span>
                <Button
                  disabled={disabled}
                  label={tr(muted ? "settings.bot.proactive.channels.unmuteNamed" : "settings.bot.proactive.channels.muteNamed", { name: label })}
                  onClick={() => void onChange(setMuted(source, id, !muted))}
                >
                  {tr(muted ? "settings.bot.proactive.unmute" : "settings.bot.proactive.channels.mute")}
                </Button>
                <Button
                  disabled={disabled}
                  label={tr("settings.bot.proactive.channels.removeNamed", { name: label })}
                  onClick={() => {
                    void onChange(removeChannel(source, id)).then((saved) => {
                      if (saved) setRemoved({ id, label, details, muted });
                    });
                  }}
                >
                  {tr("settings.bot.proactive.channels.remove")}
                </Button>
              </li>
            );
          })}
        </ul>
      ) : (
        <span data-proactive-channels-empty="" style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "17px" }}>
          {tr("settings.bot.proactive.channels.empty", { platform: source === "slack" ? "Slack" : "Discord" })}
        </span>
      )}

      {undo ? (
        <div ref={undoRow} role="status" data-proactive-channel-undo="" style={{ alignItems: "center", color: "var(--fg-muted)", display: "flex", fontSize: 12, gap: 8, lineHeight: "17px" }}>
          <span>{tr("settings.bot.proactive.channels.removed", { name: undo.label })}</span>
          <Button disabled={disabled} onClick={() => void onChange(putBack(source, undo))}>
            {tr("settings.bot.proactive.channels.undo")}
          </Button>
        </div>
      ) : null}

      <form
        {...imeForm}
        style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <input
          type="text"
          autoComplete="off"
          aria-label={tr(source === "slack" ? "settings.bot.proactive.slackChannelsLabel" : "settings.bot.proactive.discordChannelsLabel")}
          data-proactive-channel-input={source}
          value={draft}
          placeholder={tr(source === "slack" ? "settings.bot.proactive.slackChannelsPlaceholder" : "settings.bot.proactive.discordChannelsPlaceholder")}
          disabled={disabled}
          onChange={(event) => setDraft(event.currentTarget.value)}
          style={{ ...inputStyle, flex: "1 1 220px", minWidth: 0 }}
        />
        <Button disabled={disabled || added.length === 0} onClick={() => void submit()}>
          {tr("settings.bot.proactive.channels.add")}
        </Button>
      </form>
    </div>
  );
}

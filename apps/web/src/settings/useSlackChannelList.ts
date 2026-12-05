// Settings › Channels › Slack: the bot's channels for the channel pickers, read from the host's `list_channels` op
// once the connection is up and again on Refresh. A host that cannot list them leaves the page on manual channel IDs.
import { useEffect, useEffectEvent, useState } from "react";
import type { SlackChannelList, SlackChannelOption } from "./slackSettingsModel.ts";

export type SlackChannelListLoader = (connectionId: string) => Promise<SlackChannelList>;

export interface SlackChannelListState {
  /** True when the page can list channels now (a loader and a connected connection). */
  readonly enabled: boolean;
  readonly loading: boolean;
  readonly failed: boolean;
  /** The listed channels, undefined until a list arrived. */
  readonly channels: ReadonlyArray<SlackChannelOption> | undefined;
  readonly refresh: () => void;
}

export function useSlackChannelList(
  load: SlackChannelListLoader | undefined,
  connectionId: string | null,
  connected: boolean,
): SlackChannelListState {
  const [attempt, setAttempt] = useState(0);
  const [read, setRead] = useState<{ readonly key: string; readonly list: SlackChannelList } | null>(null);
  const key = load !== undefined && connectionId !== null && connected ? connectionId + "\u0000" + String(attempt) : null;
  // Disconnected: forget the last list, so a reconnect shows Loading and never a list from before.
  if (key === null && read !== null) setRead(null);
  // The page passes a new loader each render; the effect reads the latest one without listing again.
  const loadLatest = useEffectEvent((id: string) => (load ? load(id) : Promise.resolve<SlackChannelList>({ kind: "unavailable" })));
  // ratchet-allow react-effect-hooks -- lists the bot's Slack channels from the host when the connection comes up or Refresh is pressed
  useEffect(() => {
    if (key === null || connectionId === null) return;
    let live = true;
    void loadLatest(connectionId)
      .catch((): SlackChannelList => ({ kind: "unavailable" }))
      .then((list) => {
        if (live) setRead({ key, list });
      });
    return () => {
      live = false;
    };
  }, [key, connectionId]);
  const current = read !== null && read.key === key ? read.list : null;
  // While Refresh runs, the picker keeps the connection's last list.
  const previous =
    read !== null && connectionId !== null && read.key.startsWith(connectionId + "\u0000") && read.list.kind === "listed"
      ? read.list.channels
      : undefined;
  return {
    enabled: key !== null,
    loading: key !== null && current === null,
    failed: current?.kind === "unavailable",
    channels: current === null ? (key !== null ? previous : undefined) : current.kind === "listed" ? current.channels : undefined,
    refresh: () => setAttempt((n) => n + 1),
  };
}

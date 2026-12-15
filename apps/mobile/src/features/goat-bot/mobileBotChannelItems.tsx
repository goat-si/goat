import type { EnvironmentId } from "@goat2/contracts";

import type { SafeGTFn } from "../../i18n/safeGT";
import { MobileBotChannelsRow } from "./MobileBotChannelsRow";
import { sectionLabel } from "./MobileBotFollowedThread";
import { carded, type MobileBotHomeItem } from "./MobileBotTaskList";

/** Home's Channels section (Slack on the bot's computer); absent when nothing can open Settings. */
export function mobileBotChannelItems(
  props: {
    readonly environmentId: EnvironmentId | null;
    readonly onOpenChannels: (() => void) | undefined;
  },
  gt: SafeGTFn,
): MobileBotHomeItem[] {
  const open = props.onOpenChannels;
  if (!open) return [];
  return [
    sectionLabel("channels-label", gt("Channels")),
    ...carded([
      {
        key: "channels",
        render: () => <MobileBotChannelsRow environmentId={props.environmentId} onOpenChannels={open} />,
      },
    ]),
  ];
}


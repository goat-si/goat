import { Text, View } from "react-native";

import { GoatBotShimmerText } from "./GoatBotShimmerText";

/**
 * What an empty chat says, by why it is empty: still loading, its computer offline, a failure, or
 * truly empty. Only a chat that can be read and sent to invites a first message; the banner above
 * it carries the retry and the move for offline and failed states.
 */
export function GoatBotEmptyChat(props: {
  /** The bot whose chat this is. */
  readonly title: string;
  /** A task's own view, whose messages arrive as the task runs. */
  readonly taskView: boolean;
  readonly availability: string;
  /** The history is still arriving from a connected computer. */
  readonly historyLoading: boolean;
  /** The listed computer that refused this device, if any. */
  readonly refusedBy: string | null;
}) {
  if (props.refusedBy !== null)
    return <Line>{`Pair this device with ${props.refusedBy} again to send messages.`}</Line>;
  if (props.historyLoading || props.availability === "connecting")
    return (
      // The progress line's stepped highlight, which rests under Reduce Motion and off screen.
      <View
        accessible
        accessibilityRole="progressbar"
        accessibilityLabel="Loading messages"
        className="flex-row py-6"
      >
        <GoatBotShimmerText label="Loading messages…" animate style={{ textAlign: "center" }} />
      </View>
    );
  if (props.availability === "offline" || props.availability === "home_offline")
    return <Line>{`Messages show here once ${props.title}'s computer is back online.`}</Line>;
  if (props.availability === "error")
    return <Line>{`Couldn't load messages from ${props.title}.`}</Line>;
  if (props.taskView) return <Line>Messages for this task will appear here.</Line>;
  if (props.availability !== "ready") return <Line>No messages yet.</Line>;
  return (
    <Line>{`Ask ${props.title} for anything. It answers here and starts work in its own threads.`}</Line>
  );
}

function Line(props: { readonly children: string }) {
  return <Text className="py-6 text-center text-foreground-muted">{props.children}</Text>;
}

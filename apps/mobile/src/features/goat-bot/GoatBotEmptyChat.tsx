import type { ReactNode } from "react";
import { Pressable, Text, View } from "react-native";

import { GOAT_BOT_NEW_ROUTINE_DRAFT } from "./goatBotDraftRequests";
import { GoatBotShimmerText } from "./GoatBotShimmerText";
import { MobileBotSvgIcon, type MobileBotSvgIconName } from "./MobileBotSvgChips";

interface StarterPrompt {
  readonly id: string;
  readonly label: string;
  readonly icon: MobileBotSvgIconName;
  readonly draft: string;
}

const MAIN_BOT_STARTERS: ReadonlyArray<StarterPrompt> = [
  {
    id: "research",
    label: "Research & summarize",
    icon: "sparkles",
    draft: "Research and summarize ",
  },
  {
    id: "plan",
    label: "Plan & draft",
    icon: "pencil",
    draft: "Help me plan and draft ",
  },
  {
    id: "routine",
    label: "Set up a routine",
    icon: "repeat",
    draft: GOAT_BOT_NEW_ROUTINE_DRAFT,
  },
  {
    id: "coding",
    label: "Start a coding task",
    icon: "code",
    draft: "Start a coding task: ",
  },
];

const MEMBER_BOT_STARTERS: ReadonlyArray<StarterPrompt> = [
  {
    id: "status",
    label: "Check status",
    icon: "briefcase",
    draft: "Give me a quick status update on ",
  },
  {
    id: "plan-next",
    label: "Plan next steps",
    icon: "pencil",
    draft: "Help me plan the next steps for ",
  },
  {
    id: "routine",
    label: "Set up a routine",
    icon: "repeat",
    draft: GOAT_BOT_NEW_ROUTINE_DRAFT,
  },
  {
    id: "coding",
    label: "Run a coding task",
    icon: "code",
    draft: "Start a coding task: ",
  },
];

/**
 * What an empty chat says, by why it is empty: still loading, its computer offline, a failure, or
 * truly empty. Only a chat that can be read and sent to invites a first message with calm hero
 * face and role-aware monochrome SVG starter chips (UX-STATE-01).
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
  /** Calm 56px bot hero face shown only for a truly empty ready chat. */
  readonly face?: ReactNode;
  /** Member bots get role-appropriate starter prompts distinct from the main assistant. */
  readonly isMember?: boolean;
  /** Populates the composer without overwriting existing user text; absent when chat cannot send. */
  readonly onSelectStarter?: ((draft: string) => boolean) | undefined;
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

  const starters = props.isMember ? MEMBER_BOT_STARTERS : MAIN_BOT_STARTERS;
  const onSelectStarter = props.onSelectStarter;
  return (
    <View className="items-center gap-4 px-4 py-8">
      {props.face ? <View className="items-center">{props.face}</View> : null}
      <Text className="max-w-[300px] text-center text-sm leading-5 text-foreground-muted">
        {`Ask ${props.title} for anything. It answers here and starts work in its own threads.`}
      </Text>
      {onSelectStarter ? (
        <View
          accessibilityLabel="Starter prompts"
          className="flex-row flex-wrap justify-center gap-2 pt-1"
        >
          {starters.map((starter) => (
            <Pressable
              key={starter.id}
              testID={`goat-bot-starter-${starter.id}`}
              accessibilityRole="button"
              accessibilityLabel={starter.label}
              onPress={() => onSelectStarter(starter.draft)}
              className="min-h-[44px] flex-row items-center gap-2 rounded-full border border-border bg-grouped-card px-3.5 py-2 active:opacity-75"
            >
              <MobileBotSvgIcon name={starter.icon} size={15} colorClassName="accent-icon" />
              <Text className="text-sm font-medium text-foreground">{starter.label}</Text>
            </Pressable>
          ))}
        </View>
      ) : null}
    </View>
  );
}

function Line(props: { readonly children: string }) {
  return <Text className="py-6 text-center text-foreground-muted">{props.children}</Text>;
}

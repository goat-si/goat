import type { ReactNode } from "react";
import { Pressable, Text, View } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";
import { PerceivedLatencySkeleton } from "../../components/motion/PerceivedLatencySkeleton";
import { GoatBotShimmerText } from "./GoatBotShimmerText";
import { MobileBotSvgIcon, type MobileBotSvgIconName } from "./MobileBotSvgChips";

interface StarterPrompt {
  readonly id: string;
  readonly label: string;
  readonly icon: MobileBotSvgIconName;
  readonly draft: string;
}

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
  const gt = useSafeGT();
  const mainStarters: ReadonlyArray<StarterPrompt> = [
    { id: "research", icon: "sparkles", label: gt("Research & summarize", { $context: "botStarter.researchLabel" }), draft: gt("Research and summarize ", { $context: "botStarter.researchDraft" }) },
    { id: "plan", icon: "pencil", label: gt("Plan & draft", { $context: "botStarter.planLabel" }), draft: gt("Help me plan and draft ", { $context: "botStarter.planDraft" }) },
    { id: "routine", icon: "repeat", label: gt("Set up a routine", { $context: "botStarter.routineLabel" }), draft: gt("Set up a routine: ", { $context: "botStarter.routineDraft" }) },
    { id: "coding", icon: "code", label: gt("Start a coding task", { $context: "botStarter.codingLabel" }), draft: gt("Start a coding task: ", { $context: "botStarter.codingDraft" }) },
  ];
  const memberStarters: ReadonlyArray<StarterPrompt> = [
    { id: "status", icon: "briefcase", label: gt("Check status", { $context: "botStarter.statusLabel" }), draft: gt("Give me a quick status update on ", { $context: "botStarter.statusDraft" }) },
    { id: "plan-next", icon: "pencil", label: gt("Plan next steps", { $context: "botStarter.nextLabel" }), draft: gt("Help me plan the next steps for ", { $context: "botStarter.nextDraft" }) },
    mainStarters[2]!,
    { id: "coding", icon: "code", label: gt("Run a coding task", { $context: "botStarter.memberCodingLabel" }), draft: mainStarters[3]!.draft },
  ];
  if (props.refusedBy !== null)
    return (
      <Line>
        {gt("Pair this device with {machine} again to send messages.", { machine: props.refusedBy })}
      </Line>
    );
  if (props.availability === "connecting") return <Line>{gt("Connecting to machine…")}</Line>;
  if (props.availability === "offline" || props.availability === "home_offline")
    return (
      <Line>
        {gt("Messages show here once {name}'s computer is back online.", { name: props.title })}
      </Line>
    );
  if (props.historyLoading)
    return (
      // The progress line's stepped highlight, which rests under Reduce Motion and off screen.
      <View
        accessible
        accessibilityRole="progressbar"
        accessibilityLabel={gt("Loading messages")}
        className="min-h-[400px] items-center justify-center gap-4 px-4 py-6"
      >
        <PerceivedLatencySkeleton variant="conversation-compact" className="max-w-[320px]" />
        <GoatBotShimmerText
          label={gt("Loading messages…")}
          animate
          style={{ textAlign: "center" }}
        />
      </View>
    );
  if (props.availability === "error")
    return <Line>{gt("Couldn't load messages from {name}.", { name: props.title })}</Line>;
  if (props.taskView) return <Line>{gt("Messages for this task will appear here.")}</Line>;
  if (props.availability !== "ready") return <Line>{gt("No messages yet.")}</Line>;

  const starters = props.isMember ? memberStarters : mainStarters;
  const onSelectStarter = props.onSelectStarter;
  return (
    <View className="min-h-[400px] items-center justify-center gap-4 px-4 py-8">
      {props.face ? <View className="items-center">{props.face}</View> : null}
      <Text className="max-w-[300px] text-center text-sm leading-5 text-foreground-muted">
        {gt("Ask {name} for anything. It answers here and starts work in its own threads.", {
          name: props.title,
        })}
      </Text>
      {onSelectStarter ? (
        <View
          accessibilityLabel={gt("Starter prompts")}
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
  return <View className="min-h-[400px] justify-center"><Text className="py-6 text-center text-foreground-muted">{props.children}</Text></View>;
}

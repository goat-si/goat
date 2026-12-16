import {
  GOAT_BOT_NOT_ACCEPTED,
  goatBotChoiceLetter,
  goatBotReceiptLabel,
  goatBotRejectionText,
  type GoatBotActivity,
  type GoatBotAccent,
  type GoatBotFaceState,
  type GoatBotGroupPosition,
  type GoatBotRow,
} from "@goat2/client-runtime/goatBot";
import { useEffect, type ReactNode } from "react";
import { AccessibilityInfo, Platform, Pressable, Text, View } from "react-native";

import { GoatWordmark } from "../../components/GoatWordmark";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { GoatBotProgressFace } from "./GoatBotFace";
import { GoatBotMessageActions } from "./GoatBotMessageActions";
import { goatBotPicture, goatBotPictureFontSize } from "./goatBotAvatarPicture";
import { GoatBotShimmerText } from "./GoatBotShimmerText";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";

const timeFormat = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });

/** A message's clock time, or nothing when its timestamp cannot be read. */
export function goatBotTime(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? "" : timeFormat.format(date);
}

/** A new speaker or a pause opens a group with more air; messages inside a group stay close. */
export const goatBotRowGap = (position: GoatBotGroupPosition) =>
  position === "single" || position === "first" ? 16 : 4;

/** Softens touching inner-left corners (6px) for consecutive grouped bot bubbles (`IMG_3218.png`). */
export function goatBotGroupedCornerStyle(groupPosition?: GoatBotGroupPosition) {
  if (!groupPosition || groupPosition === "single") return undefined;
  if (groupPosition === "first") return { borderBottomLeftRadius: 6 };
  if (groupPosition === "middle") return { borderTopLeftRadius: 6, borderBottomLeftRadius: 6 };
  return { borderTopLeftRadius: 6 };
}

/**
 * The bot's small avatar: its chosen emoji or initial, on its color when it has one, else the goat
 * mark on the neutral avatar circle.
 */
function GoatBotAvatar(props: {
  readonly emoji?: string | null | undefined;
  readonly accent?: GoatBotAccent | null | undefined;
}) {
  const emoji = goatBotPicture(props.emoji);
  const accent = emoji !== null ? (props.accent ?? null) : null;
  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      className="h-5 w-5 items-center justify-center rounded-full border border-goat-avatar-border bg-goat-avatar"
      style={accent ? { backgroundColor: accent.background } : undefined}
    >
      {emoji !== null ? (
        <Text
          allowFontScaling={false}
          className="text-goat-avatar-foreground"
          style={{
            fontSize: Math.min(11, goatBotPictureFontSize(emoji, 20)),
            lineHeight: 14,
            ...(accent ? { color: accent.foreground } : {}),
          }}
          numberOfLines={1}
        >
          {emoji}
        </Text>
      ) : (
        <GoatWordmark height={10} colorClassName="accent-goat-avatar-foreground" />
      )}
    </View>
  );
}

/** Opens a run of messages the bot sent on its own, so an update never reads as a reply. */
export function GoatBotUpdateLabel(props: {
  readonly profilePhoto?: ReactNode;
  readonly at: string;
  readonly name: string;
  readonly emoji?: string | null | undefined;
  readonly accent?: GoatBotAccent | null | undefined;
}) {
  const caption = useScaledTextRole("label");
  const time = goatBotTime(props.at);
  return (
    <View className="flex-row items-center gap-2" style={{ marginLeft: 14 }}>
      {props.profilePhoto ?? <GoatBotAvatar emoji={props.emoji} accent={props.accent} />}
      <Text className="text-foreground-muted" style={caption}>
        {`${props.name} · Update${time ? ` · ${time}` : ""}`}
      </Text>
    </View>
  );
}

/** The bot's words: a tailless soft card on the left, the person's pill without its contrast. */
export function GoatBotCard(props: {
  readonly children: ReactNode;
  readonly groupPosition?: GoatBotGroupPosition;
  /** Holds a live visual: takes the chat's full width, so the chart or page is never squeezed. */
  readonly wide?: boolean;
  /** The words a long press offers to copy, select or share; absent, the card has no long press. */
  readonly actionsText?: string | undefined;
}) {
  const groupedCorners = goatBotGroupedCornerStyle(props.groupPosition);
  // A 1px edge so the bot's bubble reads as a shape on the dark canvas, as in Grok (owner 2026-12-07, #4266).
  const className = props.wide
    ? "self-stretch border border-goat-bot-message-border bg-goat-bot-message"
    : "self-start border border-goat-bot-message-border bg-goat-bot-message";
  const maxWidth = props.wide ? ("100%" as const) : ("88%" as const);
  const wrapped = props.actionsText !== undefined;
  const card = (
    <View
      testID={props.wide ? "goat-bot-card-wide" : undefined}
      className={className}
      style={[
        // Wrapped, the long press surface holds the width limit, so it is not applied twice.
        { borderRadius: 18, paddingHorizontal: 14, paddingVertical: 9, ...(wrapped ? {} : { maxWidth }) },
        groupedCorners,
      ]}
    >
      {props.children}
    </View>
  );
  if (props.actionsText === undefined) return card;
  return (
    <GoatBotMessageActions
      text={props.actionsText}
      alignSelf={props.wide ? "stretch" : "flex-start"}
      style={{ maxWidth }}
    >
      {card}
    </GoatBotMessageActions>
  );
}

/**
 * The person's own words: a tailless, high-contrast neutral pill on the right. It stays in the
 * theme's person color in every chat; a member bot's color marks who speaks, on its avatar only. A
 * long press offers Copy, Select text and Share for its words.
 */
export function GoatBotPersonPill(props: {
  readonly children: ReactNode;
  readonly actions?:
    | {
        readonly text: string;
        /** Makes the pill one screen reader element with the actions; leave out when it holds files. */
        readonly accessibilityLabel?: string | undefined;
      }
    | undefined;
}) {
  const pill = (
    <View
      className="bg-goat-person-message"
      style={{
        borderRadius: 20,
        paddingHorizontal: 14,
        paddingVertical: 9,
        ...(props.actions ? {} : { maxWidth: "80%" as const }),
      }}
    >
      {props.children}
    </View>
  );
  if (!props.actions) return pill;
  return (
    <GoatBotMessageActions
      text={props.actions.text}
      accessibilityLabel={props.actions.accessibilityLabel}
      style={{ maxWidth: "80%" }}
    >
      {pill}
    </GoatBotMessageActions>
  );
}

/**
 * The message this one answers, quoted the same way wherever a reply appears: a small outlined
 * card led by a reply arrow, so the quote reads as one without a bar down one side.
 */
export function GoatBotReplyQuote(props: { readonly text: string }) {
  const label = useScaledTextRole("label");
  return (
    <View
      accessible
      accessibilityLabel={`In reply to: ${props.text}`}
      className="self-start rounded-xl border border-border px-2.5 py-1.5"
      style={{ marginLeft: 14, maxWidth: "88%" }}
    >
      <Text numberOfLines={2} className="text-foreground-muted" style={label}>
        {"↩ "}
        {props.text}
      </Text>
    </View>
  );
}

type GoatBotUserRow = Extract<GoatBotRow, { kind: "user" }>;

/**
 * The time under the last message of a bot group, like the person's; phones have no hover. Copy
 * lives in the bubble's long press menu, so nothing else sits under a reply.
 */
export function GoatBotBotCaption(props: {
  readonly at: string;
  readonly groupPosition: GoatBotGroupPosition;
}) {
  const caption = useScaledTextRole("caption");
  const time = goatBotTime(props.at);
  const showsTime =
    time !== "" && (props.groupPosition === "last" || props.groupPosition === "single");
  if (!showsTime) return null;
  return (
    <Text
      className="text-foreground-muted"
      style={{ ...caption, marginLeft: 14 }}
      accessibilityLabel={`Sent at ${time}`}
    >
      {time}
    </Text>
  );
}

function localizedGoatBotRejectionText(
  reason: string | undefined,
  botName: string,
  gt: SafeGTFn,
): string {
  if (reason === undefined) return gt("Not Delivered");
  if (reason === GOAT_BOT_NOT_ACCEPTED) {
    return gt("{botName} did not accept this message", { botName });
  }
  if (reason === "Attachment expired. Please re-attach the file.") {
    return gt("Attachment expired. Please re-attach the file.");
  }
  if (reason.toLowerCase().includes("larger than 64 kb")) {
    return gt("Message is larger than 64 KB. Shorten it and send again.");
  }
  return goatBotRejectionText(reason, botName);
}

/**
 * The line under a person's message. Waiting, sending and failed sends say so; the latest read
 * message shows a quiet muted "Read" receipt alongside its time; otherwise the last message of a
 * group shows its time. Sent and delivered states stay quiet.
 */
export function GoatBotPersonCaption(props: {
  readonly row: GoatBotUserRow;
  readonly botName: string;
  readonly canSend: boolean;
  readonly onRetry: (key: string) => void;
  readonly onEdit?: ((key: string, text: string) => void) | undefined;
  readonly onDiscard?: ((key: string) => void) | undefined;
}) {
  const { delivery } = props.row;
  const gt = useSafeGT();
  const caption = useScaledTextRole("caption");
  if (delivery.state === "failed") {
    const canEdit =
      props.onEdit !== undefined &&
      props.row.text.length > 0 &&
      (props.row.attachments?.length ?? 0) === 0;
    // Held while offline: it goes by itself once the computer is back, so this is not an error (H-36).
    const waiting =
      delivery.waitingForConnection === true &&
      delivery.rejectionReason === undefined &&
      !props.canSend;
    const reason = !waiting && delivery.rejectionReason === undefined
      ? (() => {
          switch (delivery.failureReason) {
            case "connection": return gt("Lost connection to the computer.");
            case "preparing": return gt("The bot is still getting ready.");
            case "provider": return gt("The provider is unavailable.");
            case "rejected": return gt("The computer rejected the message.");
            case "unknown_delivery": return gt("Could not confirm delivery.");
            default: return null;
          }
        })()
      : null;
    return (
      <View className="items-end gap-y-0.5">
        <View className="flex-row flex-wrap items-center justify-end gap-x-2 gap-y-0.5">
          {waiting ? (
            <Text className="flex-shrink text-right text-foreground-muted" style={caption}>
              {gt("Sends when back online")}
            </Text>
          ) : (
            <Text
              accessibilityRole="alert"
              className="flex-shrink text-right text-danger-foreground"
              style={caption}
            >
              {localizedGoatBotRejectionText(delivery.rejectionReason, props.botName, gt)}
            </Text>
          )}
          {delivery.rejectionReason === undefined && !waiting ? (
            <Pressable
              accessibilityRole="button"
              disabled={!props.canSend}
              onPress={() => props.onRetry(delivery.clientKey)}
              className="min-h-[44px] min-w-[44px] android:min-h-[48px] android:min-w-[48px] items-center justify-center px-3 active:opacity-70"
            >
              <Text className="text-sm text-foreground">{gt("Retry")}</Text>
            </Pressable>
          ) : null}
          {canEdit ? (
            <Pressable
              accessibilityRole="button"
              onPress={() => props.onEdit?.(delivery.clientKey, props.row.text)}
              className="min-h-[44px] min-w-[44px] android:min-h-[48px] android:min-w-[48px] items-center justify-center px-3 active:opacity-70"
            >
              <Text className="text-sm text-foreground">{gt("Edit")}</Text>
            </Pressable>
          ) : null}
          <Pressable
            accessibilityRole="button"
            onPress={() => props.onDiscard?.(delivery.clientKey)}
            className="min-h-[44px] min-w-[44px] android:min-h-[48px] android:min-w-[48px] items-center justify-center px-3 active:opacity-70"
          >
            <Text className="text-sm text-foreground">{gt("Discard")}</Text>
          </Pressable>
        </View>
        {reason ? (
          <Text
            testID="goat-bot-failure-reason"
            numberOfLines={1}
            ellipsizeMode="tail"
            className="text-right text-foreground-muted"
            style={caption}
            accessibilityLabel={gt("Reason: {reason}", { reason })}
          >
            {reason}
          </Text>
        ) : null}
      </View>
    );
  }
  const pending =
    delivery.state === "queued" || delivery.state === "sending"
      ? goatBotReceiptLabel(delivery, goatBotTime, props.botName)
      : null;
  const endsGroup = props.row.groupPosition === "last" || props.row.groupPosition === "single";
  const time = goatBotTime(props.row.createdAt);
  const showRead = props.row.showReceipt && delivery.state === "read";
  if (!pending && !showRead && (!endsGroup || !time)) return null;
  const readTime = delivery.state === "read" ? goatBotTime(delivery.readAt) : "";
  const label = pending
    ? pending.text
    : showRead
      ? endsGroup && time
        ? `Read · ${time}`
        : "Read"
      : time;
  const accessibilityLabel = pending
    ? pending.accessibleText
    : showRead
      ? readTime
        ? `Read by ${props.botName} at ${readTime}`
        : `Read by ${props.botName}`
      : `Sent at ${time}`;
  return (
    <Text className="text-foreground-muted" style={caption} accessibilityLabel={accessibilityLabel}>
      {label}
    </Text>
  );
}

// What a screen reader hears for a wait, one phrase per kind, so a wait reworded as more is known
// is heard once. Waiting on other work reads as working, as on web: nothing for the person to do.
const SPOKEN_WAIT = {
  you: "is waiting for you",
  usage_limit: "is paused on a usage limit",
} as const;

/**
 * What the bot is doing now, under the last message: its face and one muted line. The words get the
 * stepped highlight only while it reads or works and the line is in view; a wait on the person or on
 * other work stays still, so the line never shows motion that is not happening.
 */
export function GoatBotActivityLine(props: {
  readonly profilePhoto?: ReactNode;
  readonly activity: GoatBotActivity;
  readonly botName: string;
  /** The bot's profile avatar; an emoji replaces the drawn face. */
  readonly emoji?: string | null | undefined;
  readonly accent?: GoatBotAccent | null | undefined;
  /** Whether enough of the line shows on screen for its motion to run. */
  readonly inView: boolean;
}) {
  const label = useScaledTextRole("label");
  const { activity } = props;
  const wait =
    activity.state === "working" && (activity.wait === "you" || activity.wait === "usage_limit")
      ? activity.wait
      : null;
  const waits = wait !== null;
  const face: GoatBotFaceState =
    activity.state === "reading" ? "reading" : waits ? "waiting" : "working";
  // Screen readers hear when the bot starts or reads, not each working step, and what kind of wait
  // it is in: the live part says only that, and the step's own words are plain text beside it.
  const status = `${props.botName} ${
    wait !== null ? SPOKEN_WAIT[wait] : face === "reading" ? "is reading" : "is working"
  }`;
  const waitStatus = waits ? status : null;
  // oxlint-disable-next-line goat/react-effect-budget -- iOS has no live regions; VoiceOver hears each new wait from here.
  useEffect(() => {
    if (waitStatus !== null && Platform.OS === "ios")
      AccessibilityInfo.announceForAccessibility(waitStatus);
  }, [waitStatus]);
  return (
    <View className="min-h-[32px] flex-row items-center gap-2" style={{ marginTop: 10 }}>
      <View accessible accessibilityLiveRegion="polite" accessibilityLabel={status}>
        {props.profilePhoto ?? (
          <GoatBotProgressFace
            state={face}
            emoji={props.emoji}
            accent={props.accent}
            inView={props.inView}
          />
        )}
      </View>
      <View
        accessible
        accessibilityRole="text"
        accessibilityLabel={activity.text}
        className="min-w-0 flex-1"
      >
        {waits ? (
          <Text numberOfLines={1} className="text-foreground-muted" style={label}>
            {activity.text}
          </Text>
        ) : (
          <GoatBotShimmerText label={activity.text} animate={props.inView} style={label} />
        )}
      </View>
    </View>
  );
}

/**
 * A round letter for one choice; filled in the person's neutral colours once it is their answer,
 * in every chat.
 */
function GoatBotChoiceBadge(props: { readonly letter: string; readonly chosen?: boolean }) {
  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      className={
        props.chosen
          ? "h-[26px] w-[26px] items-center justify-center rounded-full bg-goat-person-message"
          : "h-[26px] w-[26px] items-center justify-center rounded-full border border-foreground-muted"
      }
    >
      <Text
        allowFontScaling={false}
        className={
          props.chosen
            ? "text-xs font-semibold text-goat-person-message-foreground"
            : "text-xs font-semibold text-foreground-muted"
        }
      >
        {props.letter}
      </Text>
    </View>
  );
}

/**
 * A bot question with choices: one card, the question and its lettered choices. Once answered it
 * keeps the question, dimmed, and only the picked choice; a typed answer stays the person's own
 * message, so the card keeps just the question. The last row hands over to the composer.
 */
export function GoatBotQuestionCard(props: {
  readonly children: ReactNode;
  readonly row: Extract<GoatBotRow, { kind: "bot" }>;
  readonly canAnswer: boolean;
  readonly onPick: (answer: string) => void;
  readonly onSomethingElse?: (() => void) | undefined;
  /** The question's words a long press of them offers to copy, select or share. */
  readonly actionsText?: string | undefined;
}) {
  const { row } = props;
  const label = useScaledTextRole("label");
  const open = row.options.length > 0;
  const choices = row.choices ?? row.options;
  const picked = row.answerIndex === undefined ? undefined : choices[row.answerIndex];
  const dimmed = open ? undefined : { opacity: 0.6 };
  return (
    <View
      className="self-start border border-goat-bot-message-border bg-goat-bot-message"
      style={{ borderRadius: 18, paddingHorizontal: 14, paddingVertical: 9, maxWidth: "88%" }}
    >
      {props.actionsText !== undefined ? (
        // Only the words take the long press; the choices below keep their own taps.
        <GoatBotMessageActions text={props.actionsText} style={dimmed}>
          {props.children}
        </GoatBotMessageActions>
      ) : (
        <View style={dimmed}>{props.children}</View>
      )}
      {open ? (
        <View accessibilityLabel="Choices" className="mt-1.5" style={{ marginHorizontal: -6 }}>
          {row.options.map((option, index) => (
            <Pressable
              key={option}
              accessibilityRole="button"
              accessibilityLabel={`${goatBotChoiceLetter(index)}. ${option}`}
              accessibilityState={{ disabled: !props.canAnswer }}
              disabled={!props.canAnswer}
              onPress={() => props.onPick(option)}
              // 44pt touch target; min-h-11 is only 38.5pt at the app's 14pt rem.
              className="min-h-[44px] flex-row items-center gap-2.5 rounded-xl px-1.5 py-1.5"
              style={props.canAnswer ? undefined : { opacity: 0.5 }}
            >
              <GoatBotChoiceBadge letter={goatBotChoiceLetter(index)} />
              <Text className="shrink text-foreground" style={label}>
                {option}
              </Text>
            </Pressable>
          ))}
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Something else"
            accessibilityHint="Type your own answer in the message field"
            accessibilityState={{ disabled: !props.canAnswer }}
            disabled={!props.canAnswer}
            onPress={props.onSomethingElse}
            className="min-h-[44px] flex-row items-center gap-2.5 rounded-xl px-1.5 py-1.5"
            style={props.canAnswer ? undefined : { opacity: 0.5 }}
          >
            <GoatBotChoiceBadge letter={goatBotChoiceLetter(row.options.length)} />
            <Text className="shrink text-foreground-muted" style={label}>
              Something else
            </Text>
          </Pressable>
        </View>
      ) : picked !== undefined && row.answerIndex !== undefined ? (
        <View
          accessible
          accessibilityLabel={`You answered ${goatBotChoiceLetter(row.answerIndex)}: ${picked}${
            row.answerSending ? ", sending" : ""
          }`}
          className="mt-1.5 min-h-[44px] flex-row items-center gap-2.5"
          style={{ marginHorizontal: -6, paddingHorizontal: 6 }}
        >
          <GoatBotChoiceBadge letter={goatBotChoiceLetter(row.answerIndex)} chosen />
          <Text className="shrink text-foreground" style={label}>
            {picked}
          </Text>
          {row.answerSending ? (
            <Text className="text-xs text-foreground-muted">Sending…</Text>
          ) : null}
        </View>
      ) : null}
    </View>
  );
}

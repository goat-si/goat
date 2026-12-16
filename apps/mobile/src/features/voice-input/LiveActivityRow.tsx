import type { LiveActivity } from "@goat2/client/live-transcript";
import { memo, useState } from "react";
import { ActivityIndicator, Pressable, Text, View } from "react-native";
import { useSafeGT } from "../../i18n/safeGT";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { LiveGlyph, type LiveGlyphName } from "./LivePresenceOrb";

const KIND_GLYPH: Record<LiveActivity["activity"], LiveGlyphName> = {
  thread_search: "search",
  thread_read: "file",
  thread_send: "send",
  thread_dispatch: "branch",
  mcp_call: "plug",
  computer_use: "pointer",
  browser: "world",
  memory: "book",
  notice: "check",
  tool: "tool",
};

/** Names from the workspace are data: shown as text, cut to one line, never interpreted. */
function param(item: LiveActivity, name: string) {
  const value = item.title.params?.[name];
  return value === undefined ? "" : String(value).replace(/\s+/gu, " ").slice(0, 120);
}

function useTitle(item: LiveActivity) {
  const gt = useSafeGT();
  const thread = param(item, "thread") || item.target?.title || "";
  switch (item.title.key) {
    case "live.card.thread.running": {
      const step = param(item, "step");
      return step ? gt("Thread is working · {step}", { step }) : gt("Thread is working");
    }
    case "live.card.thread.done":
      return gt("{thread} finished", { thread });
    case "live.card.thread.failed":
      return gt("{thread} didn't finish", { thread });
    case "live.card.send":
      return item.state === "done"
        ? gt("Sent to {thread}", { thread })
        : item.state === "needs_approval"
          ? gt("Send to {thread}?", { thread })
          : gt("Not sent");
    default:
      // A host card carries its own title. It is the host's words, not a translated string.
      return param(item, "title") || thread;
  }
}

function useStateWord(state: LiveActivity["state"]) {
  const gt = useSafeGT();
  switch (state) {
    case "accepted":
      return gt("Received");
    case "running":
      return gt("Running");
    case "needs_approval":
      return gt("Needs your OK");
    case "needs_input":
      return gt("Needs your answer");
    case "done":
      return gt("Finished");
    case "failed":
      return gt("Failed");
    case "declined":
      return gt("Declined");
    case "cancelled":
      return gt("Cancelled");
    default:
      return gt("Checking the result");
  }
}

/**
 * One thing the agent did, where it happened in the conversation. Neutral surface, a full
 * hairline on all four sides, state as glyph plus words. Hue appears only on the needs-you dot
 * and on a failure.
 */
export const LiveActivityRow = memo(function LiveActivityRow(props: {
  readonly item: LiveActivity;
  /** Only the newest running card turns a spinner. */
  readonly spinning: boolean;
  readonly onOpen: (target: NonNullable<LiveActivity["target"]>) => void;
  readonly onDecide?: (requestId: string, approve: boolean) => void;
}) {
  const gt = useSafeGT();
  const theme = useUniwindTheme();
  const { item, onDecide } = props;
  const needsYou = item.state === "needs_approval" || item.state === "needs_input";
  const [expanded, setExpanded] = useState(needsYou);
  const [decision, setDecision] = useState<boolean | null>(null);
  const title = useTitle(item);
  const word = useStateWord(item.state);
  const failed = item.state === "failed";
  const rows = (item.rows ?? []).slice(-5);
  const requestId = item.requestId;
  // Approve needs the exact payload on screen. Without it the person can only decline here.
  const canApprove =
    item.state === "needs_approval" &&
    item.approval !== undefined &&
    requestId !== undefined &&
    item.actions?.includes("approve") === true;
  const decide = (approve: boolean) => {
    if (!requestId || !onDecide || decision !== null) return;
    setDecision(approve);
    onDecide(requestId, approve);
  };
  const target = item.target;
  const open = expanded || needsYou;
  return (
    <View className="self-stretch rounded-[10px] border border-border-subtle bg-subtle">
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded: open }}
        accessibilityLabel={title + ", " + word}
        onPress={() => setExpanded((value) => !value)}
        className="min-h-12 flex-row items-center gap-2.5 px-3 active:opacity-70"
      >
        <LiveGlyph name={KIND_GLYPH[item.activity]} size={16} tone="--color-icon-muted" />
        <Text
          numberOfLines={open ? 3 : 1}
          className={
            "min-w-0 flex-1 text-sm font-goat-medium " +
            (failed ? "text-danger-foreground" : "text-foreground")
          }
        >
          {title}
        </Text>
        {needsYou ? <View className="size-1.5 rounded-full bg-attention" /> : null}
        {item.state === "running" && props.spinning ? (
          <ActivityIndicator size="small" color={theme["--color-icon-muted"]} />
        ) : item.state === "done" ? (
          <LiveGlyph name="check" size={16} tone="--color-icon-muted" />
        ) : failed ? (
          <LiveGlyph name="alert" size={16} tone="--color-danger-foreground" />
        ) : (
          <Text className="text-xs text-foreground-muted">{word}</Text>
        )}
        <LiveGlyph name={open ? "down" : "right"} size={16} tone="--color-icon-subtle" />
      </Pressable>
      {open ? (
        <View className="gap-2 px-3 pb-3">
          {item.approval ? (
            <View className="rounded-lg border border-border-subtle bg-card px-3 py-2">
              <Text
                lineBreakStrategyIOS="hangul-word"
                style={{ textAlign: "left" }}
                className="text-sm leading-5 text-foreground"
              >
                {item.approval.text}
              </Text>
            </View>
          ) : null}
          {rows.length > 0 ? (
            rows.map((row, index) => (
              <Text key={index} numberOfLines={2} className="text-xs leading-[18px] text-foreground-muted">
                {row.label}
              </Text>
            ))
          ) : item.detail && !item.approval ? (
            <Text numberOfLines={5} className="text-xs leading-[18px] text-foreground-muted">
              {item.detail}
            </Text>
          ) : null}
          {target || needsYou ? (
            <View className="flex-row flex-wrap items-center justify-end gap-2 pt-1">
              {target ? (
                <CardButton label={gt("Open thread")} onPress={() => props.onOpen(target)} />
              ) : null}
              {item.state === "needs_approval" && requestId && onDecide ? (
                <CardButton
                  label={item.activity === "thread_send" ? gt("Don't send") : gt("Cancel")}
                  disabled={decision !== null}
                  onPress={() => decide(false)}
                />
              ) : null}
              {canApprove && onDecide ? (
                <CardButton
                  primary
                  label={item.activity === "thread_send" ? gt("Send") : gt("Approve")}
                  disabled={decision !== null}
                  onPress={() => decide(true)}
                />
              ) : null}
            </View>
          ) : null}
        </View>
      ) : null}
    </View>
  );
});

function CardButton(props: {
  readonly label: string;
  readonly onPress: () => void;
  readonly primary?: boolean;
  readonly disabled?: boolean;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityState={{ disabled: props.disabled === true }}
      disabled={props.disabled}
      onPress={props.onPress}
      className={
        "min-h-11 justify-center rounded-full px-4 active:opacity-70 " +
        (props.primary ? "bg-primary" : "border border-border bg-card") +
        (props.disabled ? " opacity-50" : "")
      }
    >
      <Text
        className={
          "text-sm font-goat-medium " +
          (props.primary ? "text-primary-foreground" : "text-foreground")
        }
      >
        {props.label}
      </Text>
    </Pressable>
  );
}

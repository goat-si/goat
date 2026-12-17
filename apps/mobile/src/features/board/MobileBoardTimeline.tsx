import { useEffect, useRef, useState, type ElementRef } from "react";
import { Pressable, ScrollView, Text, View } from "react-native";
import type { BoardPatch } from "../../connection/board-core";
import { useSafeGT } from "../../i18n/safeGT";
import { useReduceMotionEnabled } from "../../lib/appState";
import { mobileAlias, seqLabel } from "./boardPresentation";

export function MobileBoardTimeline({
  patch,
  jumpSeq,
  jumpNonce = 0,
  selectedChannel = "all", onJump,
  onShown,
}: {
  readonly patch: BoardPatch;
  readonly jumpSeq: number | null;
  readonly jumpNonce?: number;
  readonly selectedChannel?: string;
  readonly onJump?: (seq: number) => void;
  readonly onShown: (seq: number) => void;
}) {
  const gt = useSafeGT();
  const reduceMotion = useReduceMotionEnabled();
  const scroll = useRef<ElementRef<typeof ScrollView>>(null);
  const positions = useRef<Record<number, number>>({});
  const [highlight, setHighlight] = useState<number | null>(null);
  const [preview, setPreview] = useState<number | null>(null);
  const jump = (seq: number) => {
    const y = positions.current[seq];
    if (y !== undefined) scroll.current?.scrollTo({ y, animated: false });
    if (!reduceMotion) setHighlight(seq);
  };
  // oxlint-disable-next-line goat/react-effect-budget -- Mark the host projection read when it is shown.
  useEffect(() => {
    onShown(patch.summary.highWaterSeq);
  }, [onShown, patch.summary.highWaterSeq]);
  // oxlint-disable-next-line goat/react-effect-budget -- An external jump scrolls the mounted native view.
  useEffect(() => {
    if (jumpSeq === null) return;
    jump(jumpSeq);
  }, [jumpSeq, jumpNonce]);
  // oxlint-disable-next-line goat/react-effect-budget -- Clear the temporary jump highlight.
  useEffect(() => {
    if (highlight === null) return;
    const timer = setTimeout(() => setHighlight(null), 200);
    return () => clearTimeout(timer);
  }, [highlight]);
  const events = selectedChannel === "all" ? patch.events : patch.events.filter(event => (event.channel || "main") === selectedChannel);
  const aliases = new Map(patch.members.map(member => [member.memberId, mobileAlias(member)]));
  const archived = patch.channels?.some(row => row.name === selectedChannel && row.archived);
  const missing = jumpSeq !== null && !patch.events.some((event) => event.seq === jumpSeq);
  return (
    <ScrollView ref={scroll} className="flex-1" keyboardShouldPersistTaps="handled">
      <View className="m-4 gap-2 rounded-lg border border-border bg-card p-4">
        <Text className="text-xs font-medium text-foreground-muted">{gt("Activity")}</Text>
        {missing ? (
          <Text className="text-foreground">{gt("This update is unavailable.")}</Text>
        ) : null}
        {archived ? <Text className="text-foreground-muted">{gt("#{channel} is archived and read-only.", { channel: selectedChannel })}</Text> : null}
        {!events.length && selectedChannel !== "all" ? <Text className="text-foreground-muted">{gt("No updates in #{channel}. Select All to see other channels.", { channel: selectedChannel })}</Text> : null}
        {events.map((event, index) => (
          <View
            key={event.eventId}
            onLayout={(e) => {
              positions.current[event.seq] = e.nativeEvent.layout.y;
              if (event.seq === jumpSeq) scroll.current?.scrollTo({ y: e.nativeEvent.layout.y, animated: false });
            }}
            className={highlight === event.seq ? "bg-secondary p-2" : "p-2"}
          >
            {patch.summary.frozenNewAfterSeq !== undefined &&
            event.seq > patch.summary.frozenNewAfterSeq &&
            (index === 0 ||
              (events[index - 1]?.seq ?? -1) <= patch.summary.frozenNewAfterSeq) ? (
              <View className="flex-row items-center gap-2">
                <View className="flex-1 border-t border-border" />
                <Text className="text-xs text-foreground-muted">
                  {gt("New", { $context: "boardDivider" })}
                </Text>
                <View className="flex-1 border-t border-border" />
              </View>
            ) : null}
            <View className="flex-row flex-wrap items-center gap-2">
              <Pressable
                className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border px-2"
                accessibilityRole="button"
                accessibilityLabel={gt("Go to #{seq}", { seq: event.seq })}
                onPress={() => jump(event.seq)}
                onLongPress={() => setPreview(preview === event.seq ? null : event.seq)}
              >
                <Text style={{ fontVariant: ["tabular-nums"] }} className="text-xs text-foreground">
                  {seqLabel(event.seq)}
                </Text>
              </Pressable>
              {event.channel && event.channel !== "main" ? <Text className="rounded border border-border px-2 text-xs text-foreground-muted">#{event.channel}</Text> : null}
              {event.author?.type === "member" && aliases.get(event.author.memberId) ? <Text className="shrink text-xs text-foreground-muted">{aliases.get(event.author.memberId)}</Text> : null}
              {event.untrustedSource ? (
                <Text className="rounded border border-border px-2 text-xs text-foreground-muted">
                  {gt("External content")}
                </Text>
              ) : null}
            </View>
            <Text numberOfLines={preview === event.seq ? undefined : 4} className="text-foreground">
              {event.text}
            </Text>
            {event.replyTo
              ? (() => {
                  const reply = patch.events.find(
                    (candidate) => candidate.eventId === event.replyTo,
                  );
                  return reply ? (
                    <Pressable
                      className="min-h-11 min-w-11 self-start items-center justify-center rounded-full border border-border px-2"
                      accessibilityRole="button"
                      accessibilityLabel={gt("Go to #{seq}", { seq: reply.seq })}
                      onPress={() => (onJump ?? jump)(reply.seq)}
                    >
                      <Text
                        style={{ fontVariant: ["tabular-nums"] }}
                        className="text-xs text-foreground"
                      >
                        {seqLabel(reply.seq)}
                      </Text>
                    </Pressable>
                  ) : (
                    <Text className="text-foreground">{gt("This update is unavailable.")}</Text>
                  );
                })()
              : null}
          </View>
        ))}
      </View>
    </ScrollView>
  );
}

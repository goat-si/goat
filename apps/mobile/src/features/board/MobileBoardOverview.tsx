import { useState } from "react";
import { ScrollView, Pressable, Text, TextInput, View } from "react-native";
import type { BoardPatch } from "../../connection/board-core";
import { uuidv4 } from "../../lib/uuid";
import { useResolveClassNames } from "uniwind";
import { useSafeGT } from "../../i18n/safeGT";
import type { MobileBoardController } from "./useMobileBoard";
import { mobileAlias, mobileMemberStatus, mobileChannelTabs, boardReadOnly, visibleOutcomes } from "./boardPresentation";

export function MobileBoardOverview({
  patch,
  controller,
  canOperate, selectedChannel = "all", onSelectChannel, onJump,
}: {
  readonly patch: BoardPatch;
  readonly controller: MobileBoardController;
  readonly canOperate: boolean;
  readonly selectedChannel?: string;
  readonly onSelectChannel?: (channel: string) => void;
  readonly onJump?: (seq: number) => void;
}) {
  const gt = useSafeGT();
  const labels = {
    needs_you: gt("Needs you"), working: gt("Working"), done: gt("Done"),
    waiting: gt("Waiting"), muted: gt("Muted"),
  };
  const tabs = mobileChannelTabs(patch);
  const members = patch.members.filter(member => member.active);
  const placeholderStyle = useResolveClassNames("text-foreground-muted");
  const [expanded, setExpanded] = useState(false);
  const [text, setText] = useState("");
  const [conflict, setConflict] = useState(false);
  const [failed, setFailed] = useState(false);
  const readOnly = boardReadOnly(patch.summary);
  async function addOutcome() {
    if (readOnly || !canOperate || !text.trim()) return;
    const result = await controller.updatePlan({
      expectedRevision: patch.summary.planRevision ?? 0,
      goal: patch.summary.goal,
      outcomes: [
        ...patch.outcomes.map(({ id, text, channel, members }) => ({ id, text, ...(channel ? { channel } : {}), ...(members?.length ? { members } : {}) })),
        { id: uuidv4(), text: text.trim() },
      ],
    });
    if (result.ok) {
      setText("");
      setConflict(false);
      setFailed(false);
    } else {
      setConflict(result.code === "plan_conflict");
      setFailed(result.code !== "plan_conflict");
    }
  }
  return (
    <View className="m-4 gap-2 rounded-lg border border-border bg-card p-4">
      <Text className="text-xs font-medium text-foreground-muted">{gt("Goal")}</Text>
      <Text className="text-foreground">{patch.summary.goal?.title}</Text>
      <Text className="text-foreground-muted">{patch.summary.goal?.line}</Text>
      {tabs.length ? (
        <ScrollView horizontal accessibilityLabel={gt("Channels")} showsHorizontalScrollIndicator={false}>
          {tabs.map(tab => (
            <Pressable key={tab.name} accessibilityRole="tab" accessibilityState={{ selected: tab.name === selectedChannel }}
              onPress={() => onSelectChannel?.(tab.name)}
              className={tab.name === selectedChannel ? "min-h-11 flex-row items-center gap-2 rounded-lg bg-secondary px-3" : "min-h-11 flex-row items-center gap-2 px-3"}>
              <Text className="text-foreground">{tab.name === "all" ? gt("All") : "#" + tab.name}</Text>
              <Text className={tab.attentionCount ? "text-xs text-focus" : "text-xs text-foreground-muted"}>{tab.eventCount}</Text>
            </Pressable>
          ))}
        </ScrollView>
      ) : null}
      <Text className="text-xs font-medium text-foreground-muted">{gt("Outcomes")}</Text>
      {visibleOutcomes(patch.outcomes, expanded).map((item) => (
        <View key={item.id} className="gap-1">
          <Text className="text-foreground">{item.text}</Text>
          <View className="flex-row flex-wrap items-center gap-2">
            <Text className={item.status === "working" || item.status === "needs_you" ? "text-xs text-focus" : "text-xs text-foreground-muted"}>
              ● {labels[item.status ?? "waiting"]}
            </Text>
            {item.channel ? <Text className="rounded border border-border px-1 text-xs text-foreground-muted">#{item.channel.replace(/^#/, "")}</Text> : null}
            {item.hostNames?.map(host => <Text key={host} className="rounded border border-border px-1 text-xs text-foreground-muted">@{host}</Text>)}
            {item.latestSeq != null && onJump ? (
              <Pressable className="ml-auto min-h-11 min-w-11 items-center justify-center" accessibilityRole="button"
                accessibilityLabel={gt("Go to #{seq}", { seq: item.latestSeq })} onPress={() => { if (item.latestSeq != null) onJump(item.latestSeq); }}>
                <Text className="text-xs text-foreground">#{item.latestSeq}</Text>
              </Pressable>
            ) : null}
          </View>
        </View>
      ))}
      {!expanded && patch.outcomes.length > 3 ? (
        <Pressable
          accessibilityRole="button"
          className="min-h-11 min-w-11 justify-center"
          onPress={() => setExpanded(true)}
        >
          <Text className="text-foreground">{gt("Show all outcomes")}</Text>
        </Pressable>
      ) : null}
      {readOnly ? (
        <Text className="text-foreground-muted">{gt("This board is read-only.")}</Text>
      ) : canOperate ? (
        <View className="flex-row gap-2">
          <TextInput
            value={text}
            onChangeText={setText}
            accessibilityLabel={gt("Add outcome")}
            placeholder={gt("Add outcome")}
            placeholderTextColor={placeholderStyle.color}
            className="min-h-11 flex-1 rounded-lg border border-border px-3 text-foreground"
          />
          <Pressable
            accessibilityRole="button"
            accessibilityState={{ disabled: !text.trim() }}
            disabled={!text.trim()}
            className={
              !text.trim()
                ? "min-h-11 min-w-11 justify-center opacity-50"
                : "min-h-11 min-w-11 justify-center"
            }
            onPress={() => void addOutcome()}
          >
            <Text className="text-foreground">{gt("Add outcome")}</Text>
          </Pressable>
        </View>
      ) : null}
      {members.length ? <Text className="text-xs font-medium text-foreground-muted">{gt("Members")}</Text> : null}
      {members.map(member => {
        const status = mobileMemberStatus(member);
        return (
          <View key={member.memberId} className="gap-1">
            <View className="flex-row items-center gap-2">
              <Text numberOfLines={1} className="flex-1 text-sm text-foreground">{mobileAlias(member) ?? member.threadKey}</Text>
              <Text className={status === "working" ? "text-xs text-focus" : "text-xs text-foreground-muted"}>● {labels[status]}</Text>
            </View>
            <View className="flex-row flex-wrap items-center gap-2">
              {member.hostName ? <Text className="rounded border border-border px-1 text-xs text-foreground-muted">@{member.hostName}</Text> : null}
              {member.channels?.map(name => <Text key={name} className="text-xs text-foreground-muted">#{name}</Text>)}
              {member.lastReadSeq > 0 ? <Text className="text-xs text-foreground-muted">r#{member.lastReadSeq}</Text> : null}
            </View>
          </View>
        );
      })}
      {conflict ? (
        <Text className="text-foreground">{gt("The plan changed. Review it before saving.")}</Text>
      ) : null}
      {conflict || failed ? (
        <Pressable
          accessibilityRole="button"
          className="min-h-11 min-w-11 justify-center"
          onPress={() => {
            setConflict(false);
            setFailed(false);
            controller.retry();
          }}
        >
          <Text className="text-foreground">{gt("Try again")}</Text>
        </Pressable>
      ) : null}
    </View>
  );
}

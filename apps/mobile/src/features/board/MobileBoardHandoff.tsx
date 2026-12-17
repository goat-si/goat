import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "@goat2/client";
import { useRef, useState } from "react";
import { Alert, Pressable, ScrollView, Text, View } from "react-native";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useQuietThreadShells } from "../../state/entities";
import { useSafeGT } from "../../i18n/safeGT";
import { useMobileBoardPeek } from "./useMobileBoard";
import { boardReadOnly, memberDisplay } from "./boardPresentation";

export function MobileBoardHandoff(props: {
  readonly environmentId: EnvironmentId;
  readonly boardThreadId: ThreadId;
  readonly boardTitle: string;
  readonly threadId: ThreadId;
  readonly canOperate: boolean;
  readonly onBack: () => void;
  readonly onOpenThread: (thread: { environmentId: EnvironmentId; id: ThreadId }) => void;
}) {
  const gt = useSafeGT();
  const nodeId = decodeRemoteMachineThreadId(props.boardThreadId)?.nodeId;
  const memberKey = (id: string) => nodeId ? encodeRemoteMachineThreadId(nodeId, id) : id;
  const shells = useQuietThreadShells(true);
  const peek = useMobileBoardPeek({
    environmentId: props.environmentId,
    ownerThreadId: props.boardThreadId,
    enabled: true,
  });
  const [joining, setJoining] = useState(false);
  // Shown with an inline retry that reads this render's connection and permission, never an old alert's.
  const [joinError, setJoinError] = useState<string | null>(null);
  // A second tap before the first join answers must not send another.
  const joiningRef = useRef(false);
  const back = (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={gt("Back")}
      className="min-h-11 min-w-11 flex-row items-center gap-2"
      onPress={props.onBack}
    >
      <SymbolView name="chevron.left" size={16} tintColorClassName="accent-icon-muted" />
      <Text className="text-foreground">{gt("Back")}</Text>
    </Pressable>
  );
  if (peek.status === "off") return back;
  const readOnly = peek.status === "ready" && peek.summary !== null && boardReadOnly(peek.summary);
  const runJoin = () => {
    if (joiningRef.current || readOnly || !props.canOperate) return;
    joiningRef.current = true;
    setJoining(true);
    setJoinError(null);
    void peek.joinThread(props.threadId).then((result) => {
      joiningRef.current = false;
      setJoining(false);
      if (!result.ok) setJoinError(result.message);
    });
  };
  const join = () => {
    if (joiningRef.current || readOnly || !props.canOperate) return;
    Alert.alert(
      gt("Join the board for {title}?", { title: props.boardTitle }),
      undefined,
      [
        { text: gt("Cancel"), style: "cancel" },
        { text: gt("Join board"), onPress: runJoin },
      ],
      { cancelable: true },
    );
  };
  return (
    <ScrollView className="flex-1">
      <View className="gap-3 p-4">
        {back}
        <Text className="text-foreground font-semibold">{gt("Handoff details")}</Text>
        {peek.status === "error" ? (
          <Pressable
            accessibilityRole="button"
            className="min-h-11 min-w-11 justify-center"
            onPress={peek.retry}
          >
            <Text className="text-foreground">{gt("Try again")}</Text>
          </Pressable>
        ) : null}
        {peek.status === "ready" ? (
          <>
            <Text className="text-foreground">{gt("Goal")}</Text>
            <Text className="text-foreground">{peek.plan?.goal?.title}</Text>
            <Text className="text-foreground">{peek.plan?.goal?.line}</Text>
            <Text className="text-foreground">
              {gt("Outcomes")} {peek.plan?.outcomes.length}
            </Text>
            {peek.plan?.outcomes.map((outcome) => (
              <Text key={outcome.id} className="text-foreground">
                {outcome.text}
              </Text>
            ))}
            {peek.members
              .filter((member) => member.active)
              .map((member) => (
                <Text key={member.memberId} className="text-foreground">
                  {memberDisplay(
                    member.memberId,
                    shells.find(
                      (shell) =>
                        shell.environmentId === props.environmentId &&
                        shell.id === memberKey(member.threadKey),
                    )?.title,
                  )}
                </Text>
              ))}
            <Pressable
              accessibilityRole="button"
              className="min-h-11 min-w-11 justify-center"
              onPress={() =>
                props.onOpenThread({ environmentId: props.environmentId, id: props.threadId })
              }
            >
              <Text className="text-foreground">{gt("Open thread")}</Text>
            </Pressable>
            {readOnly ? (
              <Text className="text-xs text-foreground-muted">{gt("This board is read-only.")}</Text>
            ) : props.canOperate &&
              peek.summary &&
              decodeRemoteMachineThreadId(props.threadId)?.nodeId === nodeId &&
              !peek.members.some((member) => member.active && memberKey(member.threadKey) === props.threadId) ? (
              <Pressable
                accessibilityRole="button"
                disabled={joining}
                accessibilityState={{ disabled: joining, busy: joining }}
                className={
                  joining
                    ? "min-h-11 min-w-11 self-start justify-center rounded-lg border border-border px-3 opacity-50"
                    : "min-h-11 min-w-11 self-start justify-center rounded-lg border border-border px-3"
                }
                onPress={join}
              >
                <Text className="text-foreground">{gt("Join board")}</Text>
              </Pressable>
            ) : null}
            {joinError !== null && !readOnly && props.canOperate ? (
              <View className="gap-1">
                <Text accessibilityLiveRegion="polite" className="text-sm text-danger-foreground">
                  {joinError}
                </Text>
                <Pressable
                  accessibilityRole="button"
                  disabled={joining}
                  className="min-h-11 min-w-11 self-start justify-center"
                  onPress={runJoin}
                >
                  <Text className="text-foreground">{gt("Try again")}</Text>
                </Pressable>
              </View>
            ) : null}
          </>
        ) : null}
      </View>
    </ScrollView>
  );
}

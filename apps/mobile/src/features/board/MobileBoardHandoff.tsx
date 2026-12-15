import { Alert, Pressable, ScrollView, Text, View } from "react-native";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useQuietThreadShells } from "../../state/entities";
import { useSafeGT } from "../../i18n/safeGT";
import { useMobileBoardPeek } from "./useMobileBoard";
import { memberDisplay } from "./boardPresentation";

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
  const shells = useQuietThreadShells(true);
  const peek = useMobileBoardPeek({
    environmentId: props.environmentId,
    ownerThreadId: props.boardThreadId,
    enabled: true,
  });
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
  const join = () =>
    Alert.alert(gt("Join the board for {title}?", { title: props.boardTitle }), undefined, [
      {
        text: gt("Join board"),
        onPress: () => {
          void peek.joinThread(props.threadId).then((result) => {
            if (!result.ok)
              Alert.alert(result.message, undefined, [
                { text: gt("Try again"), onPress: peek.retry },
              ]);
          });
        },
      },
    ]);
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
                        shell.id === member.threadKey,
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
            {props.canOperate &&
            peek.summary &&
            !peek.members.some((member) => member.active && member.threadKey === props.threadId) ? (
              <Pressable
                accessibilityRole="button"
                className="min-h-11 min-w-11 self-start justify-center rounded-lg border border-border px-3"
                onPress={join}
              >
                <Text className="text-foreground">{gt("Join board")}</Text>
              </Pressable>
            ) : null}
          </>
        ) : null}
      </View>
    </ScrollView>
  );
}

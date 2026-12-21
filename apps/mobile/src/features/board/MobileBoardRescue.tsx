import { useAtomValue } from "@effect/atom-react";
import { StackActions, useNavigation } from "@react-navigation/native";
import { ThreadId, type EnvironmentId } from "@goat2/contracts";
import { Pressable, Text, View } from "react-native";
import type { BoardMemberRow } from "../../connection/board-core";
import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironmentServerConfig, useQuietThreadShells } from "../../state/entities";
import { orchestrationEnvironment } from "../../state/orchestration";
import { threadEnvironment } from "../../state/threads";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { useAtomCommand } from "../../state/use-atom-command";
import { memberDisplay } from "./boardPresentation";

export function MobileBoardRescue({
  environmentId,
  members,
  onClose,
  onBeforeNavigate,
}: {
  readonly environmentId: EnvironmentId;
  readonly members: ReadonlyArray<BoardMemberRow>;
  readonly onClose: () => void;
  readonly onBeforeNavigate?: (go: () => void) => void;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const shells = useQuietThreadShells(true);
  const config = useEnvironmentServerConfig(environmentId);
  const allowed = useAtomValue(
    orchestrationEnvironment.forceStopThread.permissionAtom(environmentId),
  );
  const stop = useAtomCommand(threadEnvironment.interruptTurn, { reportFailure: false });
  const forceStop = useAtomCommand(orchestrationEnvironment.forceStopThread, {
    reportFailure: false,
  });
  return (
    <View className="mx-4 mb-4 gap-2 rounded-lg border border-border bg-card p-4">
      <Text className="text-xs font-medium text-foreground-muted">{gt("Manage live work")}</Text>
      {members
        .filter((member) => member.active)
        .map((member) => {
          const threadId = ThreadId.make(member.threadKey);
          const shell = shells.find(
            (candidate) => candidate.id === threadId && candidate.environmentId === environmentId,
          );
          const runId = shell?.runtime?.activeRunId;
          const canForce =
            allowed && config?.environment.capabilities.threadForceStop === true && !!runId;
          return (
            <View key={member.memberId} className="gap-2">
              <Text className="text-foreground">
                {memberDisplay(member.memberId, shell?.title)}
              </Text>
              <View className="flex-row gap-4">
                <Pressable
                  accessibilityRole="button"
                  className="min-h-11 min-w-11 justify-center"
                  onPress={() => {
                    const push = () =>
                      navigation.dispatch(StackActions.push("Thread", { environmentId, threadId }));
                    if (onBeforeNavigate) onBeforeNavigate(push);
                    else {
                      onClose();
                      push();
                    }
                  }}
                >
                  <Text className="text-foreground">{gt("Open thread")}</Text>
                </Pressable>
                <Pressable
                  accessibilityRole="button"
                  accessibilityState={{ disabled: !runId }}
                  className={
                    !runId
                      ? "min-h-11 min-w-11 justify-center opacity-50"
                      : "min-h-11 min-w-11 justify-center"
                  }
                  disabled={!runId}
                  onPress={() => {
                    if (runId)
                      void stop({ environmentId, input: { threadId, runId } }).then((result) => {
                        if (result._tag === "Failure")
                          Dialog.alert(gt("Stop"), String(squashAtomCommandFailure(result)));
                      });
                  }}
                >
                  <Text className="text-foreground">{gt("Stop")}</Text>
                </Pressable>
                <Pressable
                  accessibilityRole="button"
                  accessibilityState={{ disabled: !canForce }}
                  className={
                    !canForce
                      ? "min-h-11 min-w-11 justify-center opacity-50"
                      : "min-h-11 min-w-11 justify-center"
                  }
                  disabled={!canForce}
                  onPress={() => {
                    if (runId)
                      Dialog.confirm({
                        title: gt("Force stop"),
                        confirmText: gt("Force stop"),
                        cancelText: gt("Cancel"),
                        destructive: true,
                        onConfirm: () => {
                          void forceStop({ environmentId, input: { threadId, runId } }).then(
                            (result) => {
                              if (result._tag === "Failure")
                                Dialog.alert(
                                  gt("Force stop"),
                                  String(squashAtomCommandFailure(result)),
                                );
                            },
                          );
                        },
                      });
                  }}
                >
                  <Text className="text-foreground">{gt("Force stop")}</Text>
                </Pressable>
              </View>
            </View>
          );
        })}
    </View>
  );
}

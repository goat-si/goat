import type { ScopedThreadRef } from "@goat/contracts";
import { View } from "react-native";
import { Button } from "../../components/ui/Button";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useThreadShell } from "../../state/entities";
import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";

export function RemoteInboxThreadRow({ threadRef, onOpen }: {
  readonly threadRef: ScopedThreadRef;
  readonly onOpen?: () => void;
}) {
  const gt = useSafeGT();
  const shell = useThreadShell(threadRef);
  const remote = decodeRemoteMachineThreadId(threadRef.threadId);
  const machine = shell?.source.remoteMachine?.name || remote?.nodeId || threadRef.environmentId;
  return (
    <View className="gap-2 rounded-[20px] border border-border bg-card p-3.5">
      <Text className="font-goat-medium text-foreground">{shell?.title || remote?.threadId || threadRef.threadId}</Text>
      {onOpen ? (
        <>
          <Text className="text-sm text-foreground-muted">{machine}</Text>
          <Button tone="secondary" label={gt("Open thread")} onPress={onOpen} />
        </>
      ) : (
        <Text accessibilityRole="alert" className="text-sm text-foreground">{gt("Update GOAT 2 on {machine}", { machine })}</Text>
      )}
    </View>
  );
}

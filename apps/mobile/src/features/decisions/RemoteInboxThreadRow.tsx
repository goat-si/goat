import { decodeRemoteMachineThreadId } from "@goat2/client";
import { scopeProjectRef } from "@goat2/client-runtime/environment";
import type { ScopedThreadRef } from "@goat2/contracts";
import { View } from "react-native";
import { Button } from "../../components/ui/Button";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { ProjectFavicon } from "../../components/ProjectFavicon";
import { useProject, useThreadShell } from "../../state/entities";

export function RemoteInboxThreadRow({ threadRef, onOpen }: {
  readonly threadRef: ScopedThreadRef;
  readonly onOpen?: () => void;
}) {
  const gt = useSafeGT();
  const shell = useThreadShell(threadRef);
  const project = useProject(shell ? scopeProjectRef(shell.environmentId, shell.projectId) : null);
  const remote = decodeRemoteMachineThreadId(threadRef.threadId);
  const machine = shell?.source.remoteMachine?.name || remote?.nodeId || threadRef.environmentId;
  return (
    <View className="gap-2 rounded-[20px] border border-border bg-card p-3.5">
      <Text className="font-goat-medium text-foreground" numberOfLines={1}>
        {shell?.title || remote?.threadId || threadRef.threadId}
      </Text>
      <View className="flex-row items-center gap-1">
        {project ? (
          <>
            <ProjectFavicon
              environmentId={project.environmentId}
              faviconPath={project.faviconPath}
              projectIcon={project.projectIcon}
              projectTitle={project.title}
              workspaceRoot={project.workspaceRoot}
              size={15}
            />
            <Text className="max-w-[45%] shrink text-sm text-foreground-muted" numberOfLines={1}>
              {project.title}
            </Text>
          </>
        ) : null}
        {onOpen ? (
          <Text className="min-w-0 flex-1 text-sm text-foreground-muted" numberOfLines={1}>
            {project ? "· " : ""}
            {machine}
          </Text>
        ) : (
          <Text accessibilityRole="alert" className="min-w-0 flex-1 text-sm text-foreground">
            {gt("Update GOAT 2 on {machine}", { machine })}
          </Text>
        )}
      </View>
      {onOpen ? <Button tone="secondary" label={gt("Open thread")} onPress={onOpen} /> : null}
    </View>
  );
}

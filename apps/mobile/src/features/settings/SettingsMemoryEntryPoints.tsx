// Small Memory entry points that Settings, the environment page and GOAT Bot rows render. They live
// apart from SettingsMemoryRouteScreen so those surfaces do not load the full Memory screen at startup.
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, MemoryReportReference } from "@goat2/contracts";
import { memoryReportTarget } from "@goat2/client-runtime/memory-presentation";
import { useNavigation } from "@react-navigation/native";
import { useCallback, useMemo } from "react";

import { useSafeGT } from "../../i18n/safeGT";
import { useThreadShell } from "../../state/entities";
import { memoryEnvironment as memory } from "../../state/memory";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { SettingsRow } from "./components/SettingsRow";
import { useMemoryReachable } from "./memoryReachability";
import { Action } from "./memoryScreenParts";
import type { MemoryScreenParams } from "./SettingsMemoryRouteScreen.logic";

/** Same explicit destination in Settings, native headers, palette and Bot reports. */
export function useMemoryNavigation(
  environmentId: EnvironmentId | null,
  extra: Omit<MemoryScreenParams, "environmentId"> = {},
) {
  const navigation = useNavigation();
  const thread = useThreadShell(extra.thread ?? null);
  const project =
    extra.project ??
    (thread && environmentId ? { environmentId, projectId: thread.projectId } : undefined);
  const visible = useMemoryReachable(environmentId);
  const destination = useMemo(
    () => ({ environmentId, ...extra, ...(project ? { project } : {}) }),
    [environmentId, extra, project],
  );
  const open = useCallback(() => {
    if (environmentId === null) return;
    navigation.navigate("SettingsMemory", destination as MemoryScreenParams);
  }, [navigation, environmentId, destination]);
  return { visible, open };
}

export function MemoryEnvironmentEntry({
  environmentId,
}: {
  readonly environmentId: EnvironmentId;
}) {
  const gt = useSafeGT();
  const { visible, open } = useMemoryNavigation(environmentId);
  const { savedConnectionsById } = useSavedRemoteConnections();
  const deviceLabel = savedConnectionsById[environmentId]?.environmentLabel ?? gt("Unknown device");
  return visible ? (
    <SettingsRow
      icon="brain"
      label={gt("Memory · {device}", { device: deviceLabel })}
      onPress={open}
    />
  ) : null;
}

export function MemoryReportLink({ reference }: { readonly reference: MemoryReportReference }) {
  const gt = useSafeGT();
  const target = memoryReportTarget(reference);
  const { visible, open } = useMemoryNavigation(target.environmentId, target);
  const allowed = useAtomValue(memory.syncStatus.permissionAtom(target.environmentId));
  if (!visible) return null;
  return (
    <Action
      label={
        allowed
          ? gt("View memory details")
          : gt("Memory read permission is required to view this report")
      }
      onPress={open}
    />
  );
}

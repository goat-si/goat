import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { useQuietThreadShell } from "../../state/entities";
import { useAtomValue } from "@effect/atom-react";
import { useRef, useState, type ReactNode } from "react";
import type { MobileBotHomeItem } from "./MobileBotTaskList";
import type {
  BotId,
  ChannelListFollowedThreadsResult,
  EnvironmentId,
  ThreadId,
} from "@goat2/contracts";
import { Alert, View } from "react-native";
import { AppText } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { localizeStatusOrProse } from "../../components/ui/statusLabels";
import { useSafeGT } from "../../i18n/safeGT";
import { channelEnvironment } from "../../state/channels";
import { useAtomCommand } from "../../state/use-atom-command";

function MobileBotFollowedThread({
  environmentId,
  botId,
  row,
  onOpen,
}: {
  readonly environmentId: EnvironmentId;
  readonly botId: BotId;
  readonly row: ChannelListFollowedThreadsResult["followedThreads"][number];
  readonly onOpen: (thread: { environmentId: EnvironmentId; id: ThreadId }) => void;
}) {
  const gt = useSafeGT();
  const thread = useQuietThreadShell(scopeThreadRef(row.environmentId, row.threadId));
  const canStop = useAtomValue(
    channelEnvironment.stopFollowingThread.permissionAtom(environmentId),
  );
  const stop = useAtomCommand(channelEnvironment.stopFollowingThread);
  const [stopping, setStopping] = useState(false);
  const stopInFlight = useRef(false);
  const stopFollowing = () => {
    if (stopInFlight.current) return;
    stopInFlight.current = true;
    setStopping(true);
    void stop({
      environmentId,
      input: { botId, environmentId: row.environmentId, threadId: row.threadId },
    })
      .then((result) => {
        if (result._tag === "Failure") Alert.alert(gt("Could not stop following this thread."));
      })
      .finally(() => {
        stopInFlight.current = false;
        setStopping(false);
      });
  };
  const statusText = row.status ? localizeStatusOrProse(row.status, gt) : null;
  return (
    <View className="gap-1.5 px-2 py-2">
      <Button
        label={thread?.title ?? gt("Open followed thread")}
        onPress={() => onOpen({ environmentId: row.environmentId, id: row.threadId })}
      />
      {statusText ? (
        <AppText className="text-xs text-foreground-muted">{statusText}</AppText>
      ) : null}
      {row.pullRequest ? (
        <AppText className="text-xs text-foreground-muted">{row.pullRequest}</AppText>
      ) : null}
      {canStop ? (
        <Button label={gt("Stop following")} loading={stopping} onPress={stopFollowing} />
      ) : null}
    </View>
  );
}

function FollowedThreadsSectionLabel() {
  const gt = useSafeGT();
  return (
    <View className="mt-5 flex-row items-center justify-between">
      <AppText className="text-xs font-medium text-foreground-muted">
        {gt("Followed threads")}
      </AppText>
    </View>
  );
}

export const sectionLabel = (
  key: string,
  text: string,
  first = false,
  action?: ReactNode,
): MobileBotHomeItem => ({
  key,
  render: () => (
    <View className={`${first ? "mt-2" : "mt-5"} flex-row items-center justify-between`}>
      <AppText className="text-xs font-medium text-foreground-muted">{text}</AppText>
      {action}
    </View>
  ),
});

export function mobileBotFollowedItems(
  environmentId: EnvironmentId | null,
  botId: BotId,
  rows: ChannelListFollowedThreadsResult["followedThreads"] | undefined,
  onOpen: (thread: { environmentId: EnvironmentId; id: ThreadId }) => void,
): MobileBotHomeItem[] {
  if (!environmentId || !rows?.length) return [];
  return [
    { key: "followed-threads", render: () => <FollowedThreadsSectionLabel /> },
    ...rows.map((row) => ({
      key: `follow:${row.threadId}`,
      render: () => (
        <MobileBotFollowedThread
          environmentId={environmentId}
          botId={botId}
          row={row}
          onOpen={onOpen}
        />
      ),
    })),
  ];
}

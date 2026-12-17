import {
  accessDenied,
  BOT_RUNNING_TASK_STATUSES,
  botComputers,
  goatBotTaskWait,
} from "@goat2/client-runtime/goatBot";
import {
  BotId,
  CHANNEL_LIST_TASKS_MAX_LIMIT,
  type EnvironmentId,
  MAIN_BOT_ID,
} from "@goat2/contracts";
import { useEffect } from "react";
import { Pressable, Text, View } from "react-native";
import { useSafeGT } from "../../i18n/safeGT";
import { channelEnvironment } from "../../state/channels";
import { useEnvironmentServerConfig } from "../../state/entities";
import { useEnvironmentQuery } from "../../state/query";
import { MobileBotPanelEmpty } from "./MobileBotPanelEmpty";
import { MobileBotMetaChip, MobileBotSvgIcon } from "./MobileBotSvgChips";
import { localizedTaskStatus, localizedTaskWait } from "./mobileBotTaskCopy";

/** This bot's running work, grouped by the computer each task runs on, from its task list. */
export function MobileBotComputer(props: {
  readonly environmentId: EnvironmentId | null;
  readonly connected: boolean;
  /** A member bot's sheet lists only its own work. */
  readonly botId: BotId | null;
  readonly botName?: string;
  /** Changes when the bot's work changes, so the machines are read again while Home stays open. */
  readonly workKey?: string;
}) {
  const { environmentId, connected, botId } = props;
  const gt = useSafeGT();
  const workKey = props.workKey ?? "";
  const botName = props.botName ?? "GOAT Bot";
  // With member bots the server lists every bot's work unless asked for one; older servers have
  // only the main bot and take no bot id.
  const config = useEnvironmentServerConfig(environmentId);
  const members = config?.environment.capabilities.goatBotMembers === true;
  const scope = botId ?? (members ? BotId.make(MAIN_BOT_ID) : null);
  // Until the config says whether this server has member bots, an unscoped read could list theirs.
  const known = botId !== null || config !== null;
  const readable = environmentId !== null && connected && known;
  const tasks = useEnvironmentQuery(
    readable
      ? channelEnvironment.listTasks({
          environmentId,
          input: {
            status: [...BOT_RUNNING_TASK_STATUSES],
            limit: CHANNEL_LIST_TASKS_MAX_LIMIT,
            ...(scope === null ? {} : { botId: scope }),
          },
        })
      : null,
  );
  const refresh = tasks.refresh;
  // oxlint-disable-next-line goat/react-effect-budget -- Work starts and moves between machines on the server; read the list again when the tab opens and when the bot's work changes.
  useEffect(() => {
    if (readable && workKey.length >= 0) refresh();
  }, [readable, refresh, workKey]);
  if (!connected)
    return (
      <Text className="text-foreground-muted">
        {gt("Running work is unavailable while {botName} is offline.", { botName })}
      </Text>
    );
  if (!known)
    return (
      <Text className="text-foreground-muted">
        {gt("Running work can't be listed from this server right now.")}
      </Text>
    );
  if (accessDenied(tasks.cause))
    return (
      <Text className="text-foreground-muted">
        {gt("This device can't read {botName}'s work.", { botName })}
      </Text>
    );
  if (tasks.cause !== null)
    return (
      <View className="gap-1">
        <Text className="text-danger-foreground">
          {gt("Couldn't load {botName}'s running work.", { botName })}
        </Text>
        <Pressable
          accessibilityRole="button"
          onPress={refresh}
          className="min-h-[44px] min-w-[44px] justify-center px-2"
        >
          <Text className="text-foreground">{gt("Try again")}</Text>
        </Pressable>
      </View>
    );
  if (tasks.data === null)
    return <Text className="text-foreground-muted">{gt("Loading running work…")}</Text>;
  const groups = botComputers(tasks.data.tasks);
  if (groups.length === 0)
    return (
      <MobileBotPanelEmpty
        title={gt("Nothing running")}
        next={gt("Work {botName} starts shows here with the computer it runs on.", { botName })}
      />
    );
  return (
    <View className="gap-4 py-2">
      {groups.map((group) => (
        <View key={group.host ?? ""} className="gap-2">
          <View className="flex-row items-center gap-2">
            <MobileBotSvgIcon
              name={group.host ? "server" : "laptop"}
              size={16}
              colorClassName="accent-icon"
              testID={`bot-active-computer-icon-${group.host ?? "home"}`}
            />
            <Text className="font-semibold text-foreground">
              {group.host ?? gt("{botName}'s computer", { botName })}
            </Text>
          </View>
          {group.tasks.map((task) => {
            const waiting = task.openQuestions.length > 0;
            // The task's own open questions and what its worker asks decide the wait, as before.
            const wait = goatBotTaskWait({
              status: task.status,
              openQuestionCount: task.openQuestions.length,
              observed: task.observed,
            });
            const statusText =
              wait !== null ? localizedTaskWait(wait, gt) : localizedTaskStatus(task.status, false, gt);
            return (
              <View key={task.taskId} className="gap-1">
                <Text className="text-foreground">{task.title}</Text>
                <MobileBotMetaChip
                  dotClassName={waiting ? "bg-attention" : "bg-status-online"}
                  label={statusText}
                />
              </View>
            );
          })}
        </View>
      ))}
      {tasks.data.nextCursor !== undefined ? (
        <Text className="text-foreground-muted">
          {gt("More tasks are running than this list shows.")}
        </Text>
      ) : null}
    </View>
  );
}

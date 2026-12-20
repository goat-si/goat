import type { BotRosterEntry } from "@goat2/client-runtime/goatBot";
import { useNavigationState } from "@react-navigation/native";
import { View } from "react-native";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";
import { MobileBotRoster } from "./MobileBotRosterPanel";
import { MobileHomeSegments } from "./MobileBotRosterView";
import { useMobileGoatBotModeWithOfflineSummary } from "./useMobileGoatBotHomeMode";

function goatBotDetailParams(bot: BotRosterEntry): ReactNavigation.RootParamList["GoatBot"] {
  if (bot.kind !== "member") return {};
  const profile: {
    readonly botId: string;
    readonly sessionThreadId?: string;
    readonly environmentId?: string;
  } = bot.profile;
  return !profile.sessionThreadId && profile.environmentId
    ? { botId: bot.profile.botId, rosterEnvironmentId: profile.environmentId }
    : { botId: bot.profile.botId };
}

export function MobileHomeModeSegments() {
  const home = useMobileGoatBotModeWithOfflineSummary();
  return home.known ? <MobileHomeSegments mode={home.mode} onSelect={home.setMode} /> : null;
}

export function MobileBotList({
  showSegments = true,
  visible = true,
}: {
  readonly showSegments?: boolean;
  /** The list is on screen; a layout that keeps it mounted underneath passes false. */
  readonly visible?: boolean;
}) {
  const selectDetail = useSelectWorkspaceDetail("GoatBot");
  const selectedKey = useNavigationState((state) => {
    const route = state?.routes?.[state.index];
    const params = route?.params as
      | { taskId?: string; environmentId?: string; threadId?: string }
      | undefined;
    const botId = (params as { botId?: string } | undefined)?.botId;
    if (route?.name === "GoatBot")
      return params?.taskId ? `task:${params.taskId}` : botId ? `bot:${botId}` : "main";
    if (route?.name === "Thread" && params?.environmentId && params.threadId)
      return `coding:${params.environmentId}:${params.threadId}`;
    return null;
  });
  return (
    <View className="flex-1 bg-screen">
      <MobileBotRoster
        header={showSegments ? <MobileHomeModeSegments /> : null}
        selectedKey={selectedKey}
        onOpenBot={(bot) =>
          selectDetail({
            name: "GoatBot",
            params: goatBotDetailParams(bot),
          })
        }
        onOpenTask={(bot, taskId) =>
          selectDetail({
            name: "GoatBot",
            params: { ...goatBotDetailParams(bot), taskId },
          })
        }
        visible={visible}
      />
    </View>
  );
}

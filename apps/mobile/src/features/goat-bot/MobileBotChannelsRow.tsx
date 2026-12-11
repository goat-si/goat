// Home's Channels section: Slack on the bot's computer in one line, and the button that opens Settings › Channels
// (pushed over this chat, so Back returns to the same bot). It says only what the computer answered.
import type { EnvironmentId } from "@goat2/contracts";
import { Text, View } from "react-native";

import { mobileSlackNeedsSetup, mobileSlackStatusText } from "../settings/mobileSlackChannel";
import { useMobileSlackChannel } from "../settings/useMobileSlackChannel";
import { MobileBotActionChip, MobileSlackLogo } from "./MobileBotSvgChips";

export function MobileBotChannelsRow(props: {
  readonly environmentId: EnvironmentId | null;
  readonly onOpenChannels: () => void;
}) {
  const { state } = useMobileSlackChannel(props.environmentId);
  const configured = state?.kind === "ready" && !mobileSlackNeedsSetup(state.config);
  return (
    <View className="gap-2">
      <View
        accessible
        accessibilityLabel={"Slack, " + mobileSlackStatusText(state)}
        className="min-h-[44px] flex-row items-center gap-3 py-1.5"
      >
        <MobileSlackLogo size={16} testID="bot-channels-icon-slack" />
        <View className="min-w-0 flex-1 gap-0.5">
          <Text className="font-medium text-foreground">Slack</Text>
          <Text testID="bot-channels-slack-status" className="text-foreground-muted">
            {mobileSlackStatusText(state)}
          </Text>
        </View>
      </View>
      <MobileBotActionChip
        leading={<MobileSlackLogo size={15} />}
        label={configured ? "Manage Slack" : "Connect Slack"}
        testID="bot-channels-open"
        onPress={props.onOpenChannels}
      />
    </View>
  );
}

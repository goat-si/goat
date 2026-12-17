// Home's Channels section: multi-platform bot channels (Slack, Discord, Telegram) on the bot's
// computer, with transparent fallback to legacy Slack on older hosts. Opens Settings › Channels.
import type { EnvironmentId } from "@goat2/contracts";
import { Text, View } from "react-native";

import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import {
  BOT_CHANNEL_PLATFORMS,
  botChannelsRowStatusText,
  connectedChannelsCount,
} from "../settings/mobileBotChannels";
import { mobileSlackNeedsSetup, type MobileSlackState } from "../settings/mobileSlackChannel";
import { useMobileBotChannels } from "../settings/useMobileBotChannels";
import {
  MobileBotActionChip,
  MobileDiscordLogo,
  MobileSlackLogo,
  MobileTelegramLogo,
} from "./MobileBotSvgChips";

function localizedLegacySlackStatus(state: MobileSlackState | null, gt: SafeGTFn): string {
  if (state === null) return gt("Checking...");
  switch (state.kind) {
    case "no_computer":
      return gt("No computer paired");
    case "offline":
      return gt("Computer offline");
    case "checking":
      return gt("Checking...");
    case "unsupported":
      return gt("Not available on this computer");
    case "desktop_only":
      return gt("Set up in the desktop app");
    case "error":
      return gt("Couldn't read Slack settings");
    case "ready": {
      if (mobileSlackNeedsSetup(state.config)) return gt("Not set up");
      switch (state.config?.status ?? "disabled") {
        case "connected":
          return gt("Connected");
        case "connecting":
          return gt("Connecting");
        case "reconnecting":
          return gt("Reconnecting");
        case "error":
          return gt("Error");
        case "disabled":
          return gt("Off");
      }
    }
  }
}

export function MobileBotChannelsRow(props: {
  readonly environmentId: EnvironmentId | null;
  readonly onOpenChannels: () => void;
}) {
  const gt = useSafeGT();
  const channels = useMobileBotChannels(props.environmentId);
  const state = channels.state;

  if (state?.kind === "legacy_slack") {
    const legacyState = channels.legacySlack.state;
    const configured = legacyState?.kind === "ready" && !mobileSlackNeedsSetup(legacyState.config);
    const statusLabel = localizedLegacySlackStatus(legacyState, gt);
    return (
      <View className="gap-1 py-2">
        <View
          accessible
          accessibilityLabel={gt("Slack, {status}", { status: statusLabel })}
          className="min-h-[44px] flex-row items-center gap-3 py-1.5"
        >
          <MobileSlackLogo size={16} testID="bot-channels-icon-slack" />
          <View className="min-w-0 flex-1 gap-0.5">
            <Text className="font-medium text-foreground">{gt("Slack")}</Text>
            <Text testID="bot-channels-slack-status" className="text-foreground-muted">
              {statusLabel}
            </Text>
          </View>
        </View>
        <MobileBotActionChip
          leading={<MobileSlackLogo size={15} />}
          label={configured ? gt("Manage Slack") : gt("Connect Slack")}
          testID="bot-channels-open"
          onPress={props.onOpenChannels}
        />
      </View>
    );
  }

  const statusLabel = botChannelsRowStatusText(state, gt);
  const hasAny =
    state?.kind === "ready" &&
    (state.connections.length > 0 || connectedChannelsCount(state.connections) > 0);
  const channelsTitle = gt("Channels");

  return (
    <View className="gap-1 py-2">
      <View
        accessible
        accessibilityLabel={gt("{channels}, {status}", {
          channels: channelsTitle,
          status: statusLabel,
        })}
        className="min-h-[44px] flex-row items-center gap-3 py-1.5"
      >
        <View className="flex-row items-center gap-1.5">
          <MobileSlackLogo size={15} testID="bot-channels-icon-slack" />
          <MobileDiscordLogo size={15} testID="bot-channels-icon-discord" />
          <MobileTelegramLogo size={15} testID="bot-channels-icon-telegram" />
        </View>
        <View className="min-w-0 flex-1 gap-0.5">
          <Text className="font-medium text-foreground">{channelsTitle}</Text>
          <Text testID="bot-channels-status" className="text-foreground-muted">
            {statusLabel}
          </Text>
        </View>
      </View>
      <MobileBotActionChip
        leading={<MobileSlackLogo size={14} />}
        icon={BOT_CHANNEL_PLATFORMS.length > 1 ? undefined : "layers"}
        label={hasAny ? gt("Manage") : gt("Connect")}
        testID="bot-channels-open"
        onPress={props.onOpenChannels}
      />
    </View>
  );
}

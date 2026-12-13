// Settings › Channels on the phone: multi-platform Slack, Discord, and Telegram 1-Click OAuth /
// deep-link onboarding and live management when `host_status.botChannels` is true, falling back
// cleanly to legacy Slack-only hosts (`MobileSlackChannelBody`).
import type { ChannelPlatform } from "@goat2/client/bot-channels";
import { useState } from "react";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";

import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { pickMobileGoatBotHomeEnvironment } from "../goat-bot/goatBotHomeMode";
import { useMobileGoatBotHomeMode } from "../goat-bot/useMobileGoatBotHomeMode";
import { MobileSlackLogo } from "../goat-bot/MobileBotSvgChips";
import { SettingsScreen } from "./components/SettingsScreen";
import {
  ChannelActionButton,
  MobileBotChannelPlatformSection,
} from "./MobileBotChannelsParts";
import {
  BOT_CHANNEL_PLATFORMS,
  botChannelPlatformLabel,
  connectedChannelsCount,
  connectionsForPlatform,
} from "./mobileBotChannels";
import {
  MobileSlackConnectionPanel,
  MobileSlackManifestCard,
  SlackButton,
} from "./MobileSlackParts";
import { MobileSlackToolOptInsCard } from "./MobileSlackToolOptIns";
import {
  mobileSlackAccess,
  mobileSlackNeedsSetup,
  mobileSlackStatusText,
  type MobileSlackAccess,
  type MobileSlackState,
} from "./mobileSlackChannel";
import { useMobileBotChannels, type MobileBotChannels } from "./useMobileBotChannels";
import type { MobileSlackChannel } from "./useMobileSlackChannel";

export function SettingsChannelsRouteScreen() {
  const gt = useSafeGT();
  const home = useMobileGoatBotHomeMode();
  const selected = pickMobileGoatBotHomeEnvironment(
    home.environments,
    home.botRef,
    home.pickedEnvironmentId,
  );
  const channels = useMobileBotChannels(selected?.environmentId ?? null);
  return (
    <SettingsScreen title={gt("Channels")}>
      <ScreenScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerClassName="gap-4 px-5 pt-4 pb-8"
      >
        <MobileBotChannelsBody channels={channels} />
      </ScreenScrollView>
    </SettingsScreen>
  );
}

function Notice(props: { readonly children: string; readonly testID: string }) {
  return (
    <Text testID={props.testID} className="text-sm text-foreground-muted">
      {props.children}
    </Text>
  );
}

type PlatformFilter = "all" | ChannelPlatform;

export function MobileBotChannelsBody(props: { readonly channels: MobileBotChannels }) {
  const gt = useSafeGT();
  const [filter, setFilter] = useState<PlatformFilter>("all");
  const { state, legacySlack, refresh, run, connectPlatform } = props.channels;

  if (state === null || state.kind === "checking") {
    return (
      <Text testID="channels-checking" className="text-sm text-foreground-muted">
        {gt("Checking...")}
      </Text>
    );
  }
  if (state.kind === "legacy_slack") {
    return <MobileSlackChannelBody slack={legacySlack} />;
  }
  if (state.kind === "no_computer") {
    return (
      <Notice testID="channels-notice-no_computer">
        {gt(
          "Pair a computer to connect Slack, Discord, or Telegram. Channels run on the computer GOAT Bot works from.",
        )}
      </Notice>
    );
  }
  if (state.kind === "offline") {
    return (
      <Notice testID="channels-notice-offline">
        {gt("{computer} is offline. Channel settings show here when it's back.", {
          computer: state.computer,
        })}
      </Notice>
    );
  }
  if (state.kind === "error") {
    return (
      <View className="gap-3">
        <Notice testID="channels-notice-error">{state.message}</Notice>
        <View className="flex-row">
          <ChannelActionButton label={gt("Try again")} testID="channels-retry" onPress={refresh} />
        </View>
      </View>
    );
  }

  const activeCount = connectedChannelsCount(state.connections);
  const visiblePlatforms =
    filter === "all" ? BOT_CHANNEL_PLATFORMS : BOT_CHANNEL_PLATFORMS.filter((p) => p === filter);
  const filterOptions: ReadonlyArray<{ readonly id: PlatformFilter; readonly label: string }> = [
    { id: "all", label: gt("All") },
    ...BOT_CHANNEL_PLATFORMS.map((platform) => ({
      id: platform,
      label: botChannelPlatformLabel(platform, gt),
    })),
  ];

  return (
    <View className="gap-4">
      <View className="flex-row items-center justify-between gap-3">
        <View className="min-w-0 flex-1 gap-0.5">
          <Text testID="channels-computer-header" className="text-lg font-semibold text-foreground">
            {state.computer}
          </Text>
          <Text testID="channels-summary-status" className="text-sm text-foreground-muted">
            {activeCount === 1
              ? gt("1 connected channel")
              : gt("{count} connected channels", { count: activeCount })}
          </Text>
        </View>
        <ChannelActionButton
          label={gt("Refresh")}
          testID="channels-refresh-all"
          onPress={refresh}
        />
      </View>

      <View
        accessibilityRole="tablist"
        testID="channels-platform-filter"
        className="flex-row flex-wrap gap-2"
      >
        {filterOptions.map((option) => {
          const selected = filter === option.id;
          return (
            <Pressable
              key={option.id}
              accessibilityRole="tab"
              accessibilityState={{ selected }}
              accessibilityLabel={option.label}
              testID={"channels-filter-" + option.id}
              onPress={() => setFilter(option.id)}
              className={
                selected
                  ? "min-h-11 min-w-11 items-center justify-center rounded-full bg-foreground px-4 py-2"
                  : "min-h-11 min-w-11 items-center justify-center rounded-full border border-border bg-card px-4 py-2"
              }
            >
              <Text
                className={
                  selected
                    ? "text-sm font-medium text-screen"
                    : "text-sm font-medium text-foreground"
                }
              >
                {option.label}
              </Text>
            </Pressable>
          );
        })}
      </View>

      {visiblePlatforms.map((platform) => (
        <MobileBotChannelPlatformSection
          key={platform}
          platform={platform}
          computer={state.computer}
          connections={connectionsForPlatform(state.connections, platform)}
          linkedUsersByConnection={state.linkedUsersByConnection}
          run={run}
          onConnect={(targetPlatform) => connectPlatform(targetPlatform)}
          onRefresh={refresh}
        />
      ))}
    </View>
  );
}

function guidance(state: MobileSlackState, gt: SafeGTFn): string | null {
  switch (state.kind) {
    case "no_computer":
      return gt(
        "Pair a computer to connect Slack. Slack runs on the computer GOAT Bot works from.",
      );
    case "offline":
      return gt("{computer} is offline. Slack settings show here when it's back.", {
        computer: state.computer,
      });
    case "checking":
      return null;
    case "unsupported":
      return gt("{computer} can't run Slack. Update GOAT on it to connect Slack.", {
        computer: state.computer,
      });
    case "desktop_only":
      return gt(
        "Slack on {computer} is set up in the GOAT desktop app: Settings › Channels › Slack. There you paste the tokens, check the connection and make link codes. GOAT on this computer doesn't share Slack tokens or link codes with phones yet. You can still create the Slack app from here.",
        { computer: state.computer },
      );
    case "error":
      return state.message;
    case "ready":
      return mobileSlackNeedsSetup(state.config)
        ? gt(
            "Slack tokens are entered in the GOAT desktop app on {computer}: Settings › Channels › Slack. Once Slack is connected, its status, Test ping, Reconnect and link codes work here on the phone.",
            { computer: state.computer },
          )
        : null;
  }
}

/** Who may use the bot from Slack, in words: linked accounts only, or everyone in the workspace with a mode. */
function accessText(access: MobileSlackAccess, gt: SafeGTFn): string {
  if (access.kind === "linked_only") return gt("Linked accounts only", { $context: "slackAccess" });
  const mode =
    access.mode === "full-access"
      ? gt("Full Access", { $context: "slackAccess" })
      : access.mode === "auto"
        ? gt("Auto", { $context: "slackAccess" })
        : access.mode === "auto-accept-edits"
          ? gt("Auto-accept edits", { $context: "slackAccess" })
          : access.mode === "approval-required"
            ? gt("Approval required", { $context: "slackAccess" })
            : gt("Custom", { $context: "slackAccess" });
  return gt("Everyone in the workspace: {mode}", { $context: "slackAccess", mode });
}

/** Legacy Slack-only body kept for backward compatibility with hosts predating `host_status.botChannels`. */
export function MobileSlackChannelBody(props: { readonly slack: MobileSlackChannel }) {
  const gt = useSafeGT();
  const { state, run, refresh } = props.slack;
  const needsSetup = state?.kind === "ready" && mobileSlackNeedsSetup(state.config);
  const text = state === null ? null : guidance(state, gt);
  const noticeId = needsSetup ? "setup" : (state?.kind ?? "none");
  const configured =
    state?.kind === "ready" && state.config !== null && !needsSetup ? state.config : null;
  return (
    <View className="gap-4">
      <View className="gap-1">
        <View className="flex-row items-center gap-2">
          <MobileSlackLogo size={20} testID="slack-logo" />
          <Text className="text-lg font-semibold text-foreground">{gt("Slack")}</Text>
        </View>
        <Text accessibilityLiveRegion="polite" testID="slack-status-text" className="text-foreground">
          {(state !== null && state.kind !== "no_computer" ? state.computer + ": " : "") +
            mobileSlackStatusText(state, gt)}
        </Text>
        {configured ? (
          <Text testID="slack-access-text" className="text-foreground-muted">
            {accessText(mobileSlackAccess(configured), gt)}
          </Text>
        ) : null}
      </View>
      {text ? <Notice testID={"slack-notice-" + noticeId}>{text}</Notice> : null}
      {state?.kind === "error" ? (
        <View className="flex-row">
          <SlackButton label={gt("Try again")} testID="slack-retry" onPress={refresh} />
        </View>
      ) : null}
      {state?.kind === "desktop_only" || needsSetup ? <MobileSlackManifestCard /> : null}
      {state?.kind === "ready" && state.config !== null && !needsSetup ? (
        <MobileSlackConnectionPanel
          computer={state.computer}
          config={state.config}
          linkedUsers={state.linkedUsers}
          run={run}
        />
      ) : null}
      {configured ? (
        <MobileSlackToolOptInsCard
          key={JSON.stringify(configured.toolOptIns ?? null)}
          config={configured}
          run={run}
        />
      ) : null}
    </View>
  );
}

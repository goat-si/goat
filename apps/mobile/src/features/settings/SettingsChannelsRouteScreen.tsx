// Settings › Channels (Slack) on the phone, for the computer GOAT Bot runs on. A host whose phone socket serves
// slack_channel (phone capability slack_channel) gets the live controls that carry no token: status, Test ping,
// Reconnect, a link code with Copy "link CODE" and Unlink. Tokens and Disconnect stay in the desktop app (phone.rs
// slack_channel_policy refuses configure and disconnect on the phone socket), so before setup the screen says where
// to paste the tokens and offers the manifest tools, which need no computer.
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { Text, View } from "react-native";

import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { pickMobileGoatBotHomeEnvironment } from "../goat-bot/goatBotHomeMode";
import { useMobileGoatBotHomeMode } from "../goat-bot/useMobileGoatBotHomeMode";
import { SettingsScreen } from "./components/SettingsScreen";
import { MobileSlackConnectionPanel, MobileSlackManifestCard, SlackButton } from "./MobileSlackParts";
import { mobileSlackNeedsSetup, mobileSlackStatusText, type MobileSlackState } from "./mobileSlackChannel";
import { useMobileSlackChannel, type MobileSlackChannel } from "./useMobileSlackChannel";

export function SettingsChannelsRouteScreen() {
  const gt = useSafeGT();
  const home = useMobileGoatBotHomeMode();
  const selected = pickMobileGoatBotHomeEnvironment(home.environments, home.botRef, home.pickedEnvironmentId);
  const slack = useMobileSlackChannel(selected?.environmentId ?? null);
  return (
    <SettingsScreen title={gt("Channels")}>
      <ScreenScrollView contentInsetAdjustmentBehavior="automatic" contentContainerClassName="gap-4 px-5 pt-4 pb-8">
        <MobileSlackChannelBody slack={slack} />
      </ScreenScrollView>
    </SettingsScreen>
  );
}

function Notice(props: { readonly children: string; readonly testID: string }) {
  return (
    <Text testID={props.testID} className="text-foreground-muted">
      {props.children}
    </Text>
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

/** The screen's content for one computer's Slack state; split out so it renders without navigation. */
export function MobileSlackChannelBody(props: { readonly slack: MobileSlackChannel }) {
  const gt = useSafeGT();
  const { state, run, refresh } = props.slack;
  const needsSetup = state?.kind === "ready" && mobileSlackNeedsSetup(state.config);
  const text = state === null ? null : guidance(state, gt);
  const noticeId = needsSetup ? "setup" : (state?.kind ?? "none");
  return (
    <View className="gap-4">
      <View className="gap-1">
        <Text className="text-lg font-semibold text-foreground">{gt("Slack")}</Text>
        <Text accessibilityLiveRegion="polite" testID="slack-status-text" className="text-foreground">
          {(state !== null && state.kind !== "no_computer" ? state.computer + ": " : "") + mobileSlackStatusText(state)}
        </Text>
      </View>
      {text ? <Notice testID={"slack-notice-" + noticeId}>{text}</Notice> : null}
      {state?.kind === "error" ? (
        <View className="flex-row">
          <SlackButton label={gt("Try again")} testID="slack-retry" onPress={refresh} />
        </View>
      ) : null}
      {state?.kind === "desktop_only" || needsSetup ? <MobileSlackManifestCard /> : null}
      {state?.kind === "ready" && state.config !== null && !needsSetup ? (
        <MobileSlackConnectionPanel computer={state.computer} config={state.config} linkedUsers={state.linkedUsers} run={run} />
      ) : null}
    </View>
  );
}


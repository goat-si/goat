// Settings › Channels (Slack) on the phone, for the computer GOAT Bot runs on. A host whose phone socket serves
// slack_channel (phone capability slack_channel) gets the live controls: status, Test ping, Reconnect, Disconnect,
// a link code with Copy "link CODE", Unlink, and token entry while setup is unfinished. Every current host keeps Slack
// settings on its desktop app, so the screen says so plainly and offers the manifest tools, which need no computer.
import { Text, View } from "react-native";

import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { pickMobileGoatBotHomeEnvironment } from "../goat-bot/goatBotHomeMode";
import { useMobileGoatBotHomeMode } from "../goat-bot/useMobileGoatBotHomeMode";
import { SettingsScreen } from "./components/SettingsScreen";
import {
  MobileSlackConnectionPanel,
  MobileSlackManifestCard,
  MobileSlackTokenEntry,
  SlackButton,
} from "./MobileSlackParts";
import { mobileSlackNeedsSetup, mobileSlackStatusText, type MobileSlackState } from "./mobileSlackChannel";
import { useMobileSlackChannel, type MobileSlackChannel } from "./useMobileSlackChannel";

export function SettingsChannelsRouteScreen() {
  const home = useMobileGoatBotHomeMode();
  const selected = pickMobileGoatBotHomeEnvironment(home.environments, home.botRef);
  const slack = useMobileSlackChannel(selected?.environmentId ?? null);
  return (
    <SettingsScreen title="Channels">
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

function guidance(state: MobileSlackState): string | null {
  switch (state.kind) {
    case "no_computer":
      return "Pair a computer to connect Slack. Slack runs on the computer GOAT Bot works from.";
    case "offline":
      return state.computer + " is offline. Slack settings show here when it's back.";
    case "checking":
      return null;
    case "unsupported":
      return state.computer + " can't run Slack. Update GOAT on it to connect Slack.";
    case "desktop_only":
      return (
        "Slack on " + state.computer + " is set up in the GOAT desktop app: Settings › Channels › Slack. " +
        "There you paste the tokens, check the connection and make link codes. GOAT on this computer doesn't share " +
        "Slack tokens or link codes with phones yet. You can still create the Slack app from here."
      );
    case "error":
      return state.message;
    case "ready":
      return null;
  }
}

/** The screen's content for one computer's Slack state; split out so it renders without navigation. */
export function MobileSlackChannelBody(props: { readonly slack: MobileSlackChannel }) {
  const { state, run, refresh } = props.slack;
  const text = state === null ? null : guidance(state);
  const needsSetup = state?.kind === "ready" && mobileSlackNeedsSetup(state.config);
  return (
    <View className="gap-4">
      <View className="gap-1">
        <Text className="text-lg font-semibold text-foreground">Slack</Text>
        <Text accessibilityLiveRegion="polite" testID="slack-status-text" className="text-foreground">
          {(state !== null && state.kind !== "no_computer" ? state.computer + ": " : "") + mobileSlackStatusText(state)}
        </Text>
      </View>
      {text ? <Notice testID={"slack-notice-" + (state?.kind ?? "none")}>{text}</Notice> : null}
      {state?.kind === "error" ? (
        <View className="flex-row">
          <SlackButton label="Try again" testID="slack-retry" onPress={refresh} />
        </View>
      ) : null}
      {state?.kind === "desktop_only" || needsSetup ? <MobileSlackManifestCard /> : null}
      {state?.kind === "ready" && needsSetup ? <MobileSlackTokenEntry config={state.config} run={run} /> : null}
      {state?.kind === "ready" && state.config !== null && !needsSetup ? (
        <MobileSlackConnectionPanel config={state.config} linkedUsers={state.linkedUsers} run={run} />
      ) : null}
    </View>
  );
}


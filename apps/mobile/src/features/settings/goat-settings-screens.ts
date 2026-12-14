import {
  createNativeStackScreen,
  type NativeStackNavigationOptions,
} from "@react-navigation/native-stack";

import { deferredScreen } from "../layout/deferredRouteScreen";

// Each page loads when it first opens; require() keeps a literal path for Metro.
const SettingsAccountDeleteRouteScreen = deferredScreen(
  () =>
    (
      require("./SettingsAccountDeleteRouteScreen") as typeof import("./SettingsAccountDeleteRouteScreen")
    ).SettingsAccountDeleteRouteScreen,
);
const SettingsAccountRouteScreen = deferredScreen(
  () =>
    (require("./SettingsAccountRouteScreen") as typeof import("./SettingsAccountRouteScreen"))
      .SettingsAccountRouteScreen,
);
const SettingsDecisionInboxRouteScreen = deferredScreen(
  () =>
    (
      require("./SettingsDecisionInboxRouteScreen") as typeof import("./SettingsDecisionInboxRouteScreen")
    ).SettingsDecisionInboxRouteScreen,
);
const SettingsChannelsRouteScreen = deferredScreen(
  () =>
    (require("./SettingsChannelsRouteScreen") as typeof import("./SettingsChannelsRouteScreen"))
      .SettingsChannelsRouteScreen,
);
const SettingsConnectorsRouteScreen = deferredScreen(
  () =>
    (
      require("./SettingsConnectorsRouteScreen") as typeof import("./SettingsConnectorsRouteScreen")
    ).SettingsConnectorsRouteScreen,
);
const SettingsGoatBotRouteScreen = deferredScreen(
  () =>
    (require("./SettingsGoatBotRouteScreen") as typeof import("./SettingsGoatBotRouteScreen"))
      .SettingsGoatBotRouteScreen,
);
const SettingsHubNodesRouteScreen = deferredScreen(
  () =>
    (require("./SettingsHubNodesRouteScreen") as typeof import("./SettingsHubNodesRouteScreen"))
      .SettingsHubNodesRouteScreen,
);
const SettingsLabsRouteScreen = deferredScreen(
  () =>
    (require("./SettingsLabsRouteScreen") as typeof import("./SettingsLabsRouteScreen"))
      .SettingsLabsRouteScreen,
);
const SettingsMemoryRouteScreen = deferredScreen(
  () =>
    (require("./SettingsMemoryRouteScreen") as typeof import("./SettingsMemoryRouteScreen"))
      .SettingsMemoryRouteScreen,
);

/** GOAT's own Settings pages, spread into Stack.tsx's Settings screens. */
export function goatSettingsScreens<Options extends NativeStackNavigationOptions>(
  pageOptions: Options,
) {
  return {
    SettingsAccount: createNativeStackScreen({
      screen: SettingsAccountRouteScreen,
      linking: "settings/account",
      options: { ...pageOptions, title: "Account" },
    }),
    SettingsAccountDelete: createNativeStackScreen({
      screen: SettingsAccountDeleteRouteScreen,
      linking: "settings/account/delete",
      options: { ...pageOptions, title: "Delete account" },
    }),
    SettingsMemory: createNativeStackScreen({
      screen: SettingsMemoryRouteScreen,
      linking: "settings/memory",
      options: { ...pageOptions, title: "Memory" },
    }),
    SettingsGoatBot: createNativeStackScreen({
      screen: SettingsGoatBotRouteScreen,
      linking: "settings/goat-bot",
      options: { ...pageOptions, title: "GOAT Bot" },
    }),
    SettingsChannels: createNativeStackScreen({
      screen: SettingsChannelsRouteScreen,
      linking: "settings/channels",
      options: { ...pageOptions, title: "Channels" },
    }),
    SettingsConnectors: createNativeStackScreen({
      screen: SettingsConnectorsRouteScreen,
      linking: "settings/connectors",
      options: { ...pageOptions, title: "Connectors" },
    }),
    SettingsHubNodes: createNativeStackScreen({
      screen: SettingsHubNodesRouteScreen,
      linking: "settings/hub-devices",
      options: { ...pageOptions, title: "Hub devices" },
    }),
    SettingsDecisionInbox: createNativeStackScreen({
      screen: SettingsDecisionInboxRouteScreen,
      linking: "settings/decision-inbox",
      options: { ...pageOptions, title: "Decision inbox" },
    }),
    SettingsLabs: createNativeStackScreen({
      screen: SettingsLabsRouteScreen,
      linking: "settings/labs",
      options: { ...pageOptions, title: "Labs" },
    }),
  };
}

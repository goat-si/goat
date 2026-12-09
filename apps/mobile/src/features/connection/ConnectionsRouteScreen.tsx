import { AppBar } from "../../components/ui/AppBar";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";

import { useNavigation } from "@react-navigation/native";
import type { EnvironmentId } from "@goat/contracts";
import { useCallback, useState } from "react";
import { Platform, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useSafeGT } from "../../i18n/safeGT";
import { AndroidScreenHeader } from "../../components/ui/AndroidScreenHeader";
import { useRemoteConnections } from "../../state/use-remote-environment-registry";
import { MobileAccountDiscoverySection } from "../cloud/MobileAccountDiscoverySection";
import { LocalEnvironmentList } from "./LocalEnvironmentList";
import { useConnectHubEntryLabel } from "./useConnectHubEntryLabel";
import { PullRequestRoutingSettings } from "./PullRequestRoutingSettings";

export function ConnectionsRouteScreen() {
  const gt = useSafeGT();
  const {
    connectedEnvironments,
    onReconnectEnvironment,
    onRemoveEnvironmentPress,
    onSetEnvironmentEnabled,
    onUpdateEnvironment,
  } = useRemoteConnections();
  const navigation = useNavigation();
  const connectHubLabel = useConnectHubEntryLabel();
  const insets = useSafeAreaInsets();
  const [expandedId, setExpandedId] = useState<EnvironmentId | null>(null);
  const handleToggle = useCallback((environmentId: EnvironmentId) => {
    setExpandedId((prev) => (prev === environmentId ? null : environmentId));
  }, []);

  return (
    <View collapsable={false} className="flex-1 bg-sheet">
      {Platform.OS === "android" ? (
        <AndroidScreenHeader
          title={gt("Environments")}
          onBack={() => navigation.goBack()}
          actions={[
            {
              accessibilityLabel: connectHubLabel,
              icon: "plus",
              onPress: () => navigation.navigate("ConnectionsNew"),
            },
          ]}
        />
      ) : (
        <AppBar
          title={gt("Environments")}
          sidebar={false}
          actions={[
            {
              accessibilityLabel: connectHubLabel,
              icon: "plus",
              onPress: () => navigation.navigate("ConnectionsNew"),
            },
          ]}
        />
      )}
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerStyle={{
          paddingBottom: Math.max(insets.bottom, 18) + 18,
          paddingHorizontal: 20,
          paddingTop: 16,
        }}
      >
        <View className="gap-5">
          <MobileAccountDiscoverySection />
          <LocalEnvironmentList
            environments={connectedEnvironments}
            expandedId={expandedId}
            onToggle={handleToggle}
            onReconnect={onReconnectEnvironment}
            onRemove={onRemoveEnvironmentPress}
            onSetEnabled={onSetEnvironmentEnabled}
            onUpdate={onUpdateEnvironment}
          />
          <PullRequestRoutingSettings />
        </View>
      </ScrollView>
    </View>
  );
}

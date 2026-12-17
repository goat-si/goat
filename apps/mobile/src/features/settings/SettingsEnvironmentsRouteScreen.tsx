import { isGoatConnectEnabled } from "@goat2/client/goat-connect";
import { LegendList } from "@legendapp/list/react-native";
import { useNavigation } from "@react-navigation/native";
import { useAtomValue } from "@effect/atom-react";
import { managedRelaySessionAtom } from "@goat2/client-runtime/relay";
import type { EnvironmentId } from "@goat2/contracts";
import { useRef, useState } from "react";
import { Platform, Pressable, RefreshControl, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SettingsScreen } from "./components/SettingsScreen";
import { deriveReadableSidePadding, SCREEN_READABLE_MAX_WIDTH } from "../../lib/adaptive-viewport";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { AndroidAnchoredMenu } from "../../components/ui/AndroidAnchoredMenu";
import { AndroidHeaderIconButton } from "../../components/ui/AndroidScreenHeader";
import { ConnectionEnvironmentRow } from "../connection/ConnectionEnvironmentRow";
import { OfflineHubRecoveryBanner } from "../connection/OfflineHubRecoveryBanner";
import { PullRequestRoutingSettings } from "../connection/PullRequestRoutingSettings";
import { splitEnvironmentSections } from "../connection/environmentSections";
import {
  computeFleetCounts,
  togglePinFleetMachine,
  useFleetUiState,
} from "../fleet/fleetModel";
import { FleetSwitcherSheet } from "../fleet/FleetSwitcherSheet";
import { MachinePill } from "../fleet/MachinePill";
import { useFleetMachines } from "../fleet/useFleetMachines";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { OnboardingDiagnosticsBanner } from "../../components/ui/OnboardingDiagnosticsBanner";
import { selectHubEnvironmentId } from "../connection/hubEnvironment";
import { useStoredHubEnvironment } from "../connection/useStoredHubEnvironment";
import { HostExecutionMachineSetting } from "./HostExecutionMachineSetting";
import { HubAccessNotice } from "./HubAccessNotice";
import { useConnectionsReady } from "../../state/workspace";
import { useRemoteConnections } from "../../state/use-remote-environment-registry";
import { relayEnvironmentDiscovery } from "../../state/relay";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  applyShowcaseLocalEnvironmentDisplayUrls,
  resolveShowcaseEnvironmentUpdateDisplayUrl,
} from "../showcase/showcaseEnvironmentRows";

const SHOWCASE_ENABLED = process.env.EXPO_PUBLIC_SHOWCASE === "1";

export function SettingsEnvironmentsRouteScreen() {
  const gt = useSafeGT();
  const {
    connectedEnvironments,
    onReconnectEnvironment,
    onRemoveEnvironmentPress,
    onSetEnvironmentEnabled,
    onUpdateEnvironment,
  } = useRemoteConnections();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const headerIconColor = useUniwindTheme()["--color-icon"];
  const environmentSections = splitEnvironmentSections({
    connectedEnvironments,
    cloudEnvironments: null,
  });
  const localEnvironments = SHOWCASE_ENABLED
    ? applyShowcaseLocalEnvironmentDisplayUrls(environmentSections.localEnvironments)
    : environmentSections.localEnvironments;
  const savedHub = useStoredHubEnvironment();
  const catalogReady = useConnectionsReady();
  const hubEnvironmentId = selectHubEnvironmentId(localEnvironments, savedHub.storedHubId);
  const hub = localEnvironments.find(
    (environment) => environment.environmentId === hubEnvironmentId,
  );
  const savedRelaySession = useAtomValue(managedRelaySessionAtom);
  const relaySession = isGoatConnectEnabled() ? savedRelaySession : null;
  const refreshRelayEnvironments = useAtomCommand(
    relayEnvironmentDiscovery.refresh,
    "relay environment refresh",
  );
  const [isRefreshingCloud, setIsRefreshingCloud] = useState(false);
  // The list keeps Settings' centered readable column on a wide pane.
  const [listWidth, setListWidth] = useState(0);
  const sidePadding = deriveReadableSidePadding({ paneWidth: listWidth, padding: 20, maxWidth: SCREEN_READABLE_MAX_WIDTH });
  const [fleetSheetOpen, setFleetSheetOpen] = useState(false);
  const fleetUi = useFleetUiState();
  const cloudRefreshPendingRef = useRef(false);
  const fleetMachines = useFleetMachines({
    environments: localEnvironments.map((environment) => ({
      environmentId: environment.environmentId,
      label: environment.environmentLabel,
      connectionState: environment.connectionState,
      isEnabled: environment.isEnabled,
      displayUrl: environment.displayUrl,
    })),
  });
  const fleetCounts = computeFleetCounts(fleetMachines);
  const onlineLocalCount = fleetCounts.online;
  async function refreshCloudEnvironments() {
    if (!relaySession || cloudRefreshPendingRef.current) return;
    cloudRefreshPendingRef.current = true;
    setIsRefreshingCloud(true);
    await refreshRelayEnvironments();
    cloudRefreshPendingRef.current = false;
    setIsRefreshingCloud(false);
  }

  const openEnvironment = (environmentId: EnvironmentId) => {
    navigation.navigate("SettingsEnvironmentDetail", { environmentId });
  };
  // The row and the header + open the same page, named after it: Pair a machine, or Change
  // machine once one is paired (the pairing page replaces the current machine then).
  const pairingLabel = hub ? gt("Change machine") : gt("Pair a machine");
  const openPairing = () =>
    navigation.navigate(
      "SettingsEnvironmentNew",
      hubEnvironmentId
        ? { intent: "change-hub", replaceEnvironmentId: hubEnvironmentId }
        : { intent: "hub" },
    );
  const handleUpdateEnvironment = (
    environmentId: EnvironmentId,
    updates: { readonly label: string; readonly displayUrl: string },
  ) => {
    if (!SHOWCASE_ENABLED) return onUpdateEnvironment(environmentId, updates);
    const actualEnvironment = environmentSections.localEnvironments.find(
      (environment) => environment.environmentId === environmentId,
    );
    const presentedEnvironment = localEnvironments.find(
      (environment) => environment.environmentId === environmentId,
    );
    return onUpdateEnvironment(environmentId, {
      ...updates,
      displayUrl:
        actualEnvironment && presentedEnvironment
          ? resolveShowcaseEnvironmentUpdateDisplayUrl({
              actualDisplayUrl: actualEnvironment.displayUrl,
              presentedDisplayUrl: presentedEnvironment.displayUrl,
              submittedDisplayUrl: updates.displayUrl,
            })
          : updates.displayUrl,
    });
  };

  const listHeader = (
    <View>
      {catalogReady && localEnvironments.length === 0 ? (
        <View className="mb-3 gap-1 px-4">
          <Text className="text-base font-goat-medium text-foreground">
            {gt("No machine paired")}
          </Text>
          <Text className="text-sm text-foreground-muted">
            {gt(
              "Pair this phone with a computer running GOAT to reach its bots, threads, and approvals here.",
            )}
          </Text>
        </View>
      ) : null}
      <View className="mb-4 gap-2">
        <Pressable
          accessibilityRole="button"
          disabled={!savedHub.loaded || !catalogReady}
          onPress={openPairing}
          className="min-h-13 flex-row items-center gap-3 rounded-[24px] bg-grouped-card px-4 active:opacity-70"
        >
          <View className="min-w-0 flex-1 py-3">
            <Text className="text-base text-foreground">
              {pairingLabel}
            </Text>
            {hub ? (
              <Text className="text-sm text-foreground-muted">{hub.environmentLabel}</Text>
            ) : null}
          </View>
          <SymbolView
            name="chevron.right"
            size={14}
            tintColorClassName="accent-chevron"
            type="monochrome"
            weight="semibold"
          />
        </Pressable>
        {savedHub.error ? (
          <OnboardingDiagnosticsBanner
            error={savedHub.error}
            stage="pairing"
            context={{ machine: hub?.environmentLabel }}
          />
        ) : null}
        {localEnvironments
          .filter((env) => env.connectionState === "error" && env.connectionError)
          .slice(0, 1)
          .map((env) => (
            <OnboardingDiagnosticsBanner
              key={`diag-${env.environmentId}`}
              error={env.connectionError}
              stage="connection"
              onRetry={() => onReconnectEnvironment(env.environmentId)}
              context={{ machine: env.environmentLabel }}
            />
          ))}
        {hub ? (
          <HubAccessNotice
            environmentId={hub.environmentId}
            label={hub.environmentLabel}
            only="no-access"
          />
        ) : null}
      </View>
      {localEnvironments.length > 1 ? (
        <View className="mb-3 gap-2">
          <View
            testID="mobile-hub-concept-card"
            className="gap-1 rounded-[20px] bg-grouped-card px-4 py-3"
          >
            <View className="flex-row items-center gap-2">
              <View className="rounded-full bg-foreground px-2 py-0.5">
                <Text className="font-goat-semibold text-2xs leading-tight text-screen">
                  {gt("Hub")}
                </Text>
              </View>
              <Text className="min-w-0 flex-1 font-goat-semibold text-sm text-foreground" numberOfLines={1}>
                {hub?.environmentLabel ?? gt("No Hub selected")}
              </Text>
            </View>
            <Text className="text-xs leading-snug text-foreground-muted">
              {gt("Always-on primary machine that coordinates your fleet, mobile sync, and bots.")}
            </Text>
          </View>
          <OfflineHubRecoveryBanner
            catalogReady={catalogReady}
            immediate
            environments={localEnvironments.map((env) => ({
              environmentId: env.environmentId,
              label: env.environmentLabel,
              connectionState: env.connectionState,
              isEnabled: env.isEnabled,
            }))}
            preferredHubId={hubEnvironmentId}
            onSwitchToMachine={openEnvironment}
            onPromoteToHub={savedHub.setHubEnvironment}
            onRetryHub={onReconnectEnvironment}
          />
          <View className="flex-row items-center justify-between gap-2 px-1">
            <MachinePill
              machineName={hub?.environmentLabel ?? null}
              onlineCount={onlineLocalCount}
              totalCount={fleetMachines.length}
              needsYouCount={fleetCounts.needsYou}
              onPress={() => setFleetSheetOpen(true)}
            />
            <Text tabular className="text-xs text-foreground-muted">
              {gt("{online}/{total} online", {
                online: onlineLocalCount,
                total: fleetMachines.length,
              })}
            </Text>
          </View>
        </View>
      ) : null}
    </View>
  );

  const listFooter = (
    <View>
      {/* Before the first pairing "Pair a machine" above does the same job. */}
      {localEnvironments.length > 0 ? (
        <View className="mt-6 gap-2">
          <Text className="px-4 text-sm font-goat-medium text-foreground-muted">
            {gt("Advanced")}
          </Text>
          <Pressable
            accessibilityRole="button"
            onPress={() => navigation.navigate("SettingsEnvironmentNew", { intent: "add-server" })}
            className="min-h-13 flex-row items-center gap-3 rounded-[24px] bg-grouped-card px-4 active:opacity-70"
          >
            <Text className="flex-1 text-base text-foreground">{gt("Pair another machine")}</Text>
            <SymbolView
              name="chevron.right"
              size={14}
              tintColorClassName="accent-chevron"
              type="monochrome"
              weight="semibold"
            />
          </Pressable>
        </View>
      ) : null}
      <HostExecutionMachineSetting />
      <PullRequestRoutingSettings />
    </View>
  );

  return (
    <SettingsScreen
      title={gt("Machines")}
      trailing={
        Platform.OS === "android" && relaySession ? (
          <AndroidAnchoredMenu
            title={gt("Environment options")}
            actions={[
              {
                id: "refresh",
                title: gt("Refresh cloud environments"),
                attributes: { disabled: isRefreshingCloud },
              },
            ]}
            onPressAction={({ nativeEvent }) => {
              if (nativeEvent.event === "refresh") void refreshCloudEnvironments();
            }}
          >
            {(open) => (
              <AndroidHeaderIconButton
                accessibilityLabel={gt("Environment options")}
                icon="ellipsis"
                onPress={open}
              />
            )}
          </AndroidAnchoredMenu>
        ) : undefined
      }
      actions={[
        ...(Platform.OS === "ios" && relaySession
          ? [
              {
                accessibilityLabel: gt("Refresh cloud environments"),
                icon: "arrow.clockwise" as const,
                disabled: isRefreshingCloud,
                onPress: () => void refreshCloudEnvironments(),
              },
            ]
          : []),
        {
          accessibilityLabel: pairingLabel,
          icon: "plus",
          tintColor: headerIconColor,
          // Like the row: wait for the saved machine, or the page could replace the wrong one.
          disabled: !savedHub.loaded || !catalogReady,
          onPress: openPairing,
        },
      ]}
    >
      <LegendList
        data={localEnvironments}
        keyExtractor={(environment) => String(environment.environmentId)}
        estimatedItemSize={76}
        recycleItems
        alwaysBounceVertical
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        style={{ flex: 1 }}
        onLayout={(event) => setListWidth(event.nativeEvent.layout.width)}
        contentContainerStyle={{
          paddingHorizontal: sidePadding,
          paddingTop: 16,
          paddingBottom: Math.max(insets.bottom, 18) + 18,
        }}
        ListHeaderComponent={listHeader}
        ListFooterComponent={listFooter}
        refreshControl={
          relaySession ? (
            <RefreshControl
              refreshing={isRefreshingCloud}
              onRefresh={() => void refreshCloudEnvironments()}
            />
          ) : undefined
        }
        renderItem={({ item, index }) => {
          const isFirst = index === 0;
          const isLast = index === localEnvironments.length - 1;
          return (
            <View
              collapsable={false}
              className={cn(
                "overflow-hidden bg-grouped-card",
                isFirst ? "rounded-t-[24px]" : undefined,
                isLast ? "rounded-b-[24px]" : undefined,
                !isFirst ? "border-t border-border-subtle" : undefined,
              )}
            >
              <ConnectionEnvironmentRow
                environment={item}
                expanded={false}
                isHub={localEnvironments.length >= 2 && item.environmentId === hubEnvironmentId}
                onToggle={() => openEnvironment(item.environmentId)}
                opensDetails
                onReconnect={onReconnectEnvironment}
                onRemove={onRemoveEnvironmentPress}
                onSetEnabled={onSetEnvironmentEnabled}
                onUpdate={handleUpdateEnvironment}
              />
            </View>
          );
        }}
      />
      <FleetSwitcherSheet
        open={fleetSheetOpen}
        machines={fleetMachines}
        selectedEnvironmentId={hubEnvironmentId}
        hubEnvironmentId={hubEnvironmentId}
        pinnedIds={fleetUi.pinnedIds}
        recentIds={fleetUi.recentIds}
        onClose={() => setFleetSheetOpen(false)}
        onSelectMachine={(environmentId) => {
          if (environmentId !== null) openEnvironment(environmentId);
        }}
        onSetHub={(environmentId) => {
          void savedHub.setHubEnvironment(environmentId);
        }}
        onTogglePin={togglePinFleetMachine}
        onPairMachine={() => navigation.navigate("SettingsEnvironmentNew")}
      />
    </SettingsScreen>
  );
}

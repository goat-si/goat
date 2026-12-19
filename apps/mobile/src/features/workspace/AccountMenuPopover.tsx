import { useIsFocused, useNavigation } from "@react-navigation/native";
import { useEffect, useState } from "react";
import { Platform, Pressable, StyleSheet, View } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { useSafeGT } from "../../i18n/safeGT";
import { useWorkspaceState } from "../../state/workspace";
import { useFleetMachineCountsForEnvironments } from "../../state/use-fleet-machine-counts";
import { useFleetUiState } from "../fleet/fleetModel";
import { openMobileMediaStudio } from "../media-gen/events";
import { useMobilePreviewDemoState, setMobilePreviewDemoState } from "../showcase/mobilePreviewDemo";
import { openSettings } from "../settings/settings-navigation";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";

/**
 * `tabHeader` sits in WorkspaceTabHeader's 44pt leading slot, flush with the row's leading edge.
 * `nativeHeader` is a UIKit bar item: the bar centers the frame itself and caps its height, so the
 * circle is centered in a square frame that fits the iPad bar (IMG_1048: the 44pt frame with a
 * left-aligned 38pt circle was clipped flat and sat lopsided in the item's glass capsule).
 */
export function AccountAvatarButton(props: {
  readonly label?: string;
  readonly onPress: () => void;
  readonly variant?: "tabHeader" | "nativeHeader";
}) {
  const gt = useSafeGT();
  const initial = (props.label?.trim().charAt(0) || "G").toUpperCase();
  const nativeHeader = props.variant === "nativeHeader";
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={gt("Account menu")}
      onPress={props.onPress}
      hitSlop={nativeHeader ? 4 : undefined}
      className={
        nativeHeader
          ? "size-[36px] items-center justify-center rounded-full active:opacity-80"
          : "size-[44px] items-start justify-center active:opacity-80 android:size-[48px]"
      }
    >
      <View
        className={
          nativeHeader
            ? "size-[34px] items-center justify-center rounded-full bg-primary"
            : "size-[38px] items-center justify-center rounded-full bg-primary"
        }
      >
        <Text className="font-goat-semibold text-base text-primary-foreground">{initial}</Text>
      </View>
    </Pressable>
  );
}

interface AccountMenuRowProps {
  readonly icon: AppSymbolName;
  readonly label: string;
  readonly badge?: string | number | null;
  readonly danger?: boolean;
  readonly onPress: () => void;
}

function AccountMenuRow(props: AccountMenuRowProps) {
  const hasBadge = props.badge !== undefined && props.badge !== null && props.badge !== 0;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      accessibilityValue={hasBadge ? { text: String(props.badge) } : undefined}
      onPress={props.onPress}
      className="min-h-[48px] flex-row items-center gap-3 px-4 py-3 active:bg-row-hover"
    >
      <SymbolView
        name={props.icon}
        size={19}
        tintColorClassName={props.danger ? "accent-danger-foreground" : "accent-icon"}
      />
      <View className="min-w-0 flex-1">
        <Text
          className={
            props.danger
              ? "font-goat-medium text-[15px] text-danger-foreground"
              : "font-goat-medium text-[15px] text-foreground"
          }
        >
          {props.label}
        </Text>
      </View>
      {hasBadge ? (
        <Text tabular className="font-goat-medium text-sm text-foreground-muted">
          {String(props.badge)}
        </Text>
      ) : null}
      {!props.danger ? (
        <SymbolView name="chevron.right" size={12} tintColorClassName="accent-icon-muted" />
      ) : null}
    </Pressable>
  );
}

/**
 * Top-left account button menu:
 * Workspace summary header + Machines & Pairing + Pull requests + Usage + Settings + Pair a machine.
 * Unshipped account/help rows stay hidden until GOAT 2 accounts land.
 */
export function AccountMenuPopover(props: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly openPrCount?: number;
  readonly suppressed?: boolean;
}) {
  const isFocused = useIsFocused();
  const demo = useMobilePreviewDemoState();
  const { open, onClose, suppressed = false } = props;

  const isOpen = open || demo.accountMenuOpen;
  const shouldDismiss = !isFocused || suppressed;
  useEffect(() => {
    if (!shouldDismiss || !isOpen) return;
    if (demo.accountMenuOpen) {
      setMobilePreviewDemoState({ accountMenuOpen: false });
    }
    if (open) onClose();
  }, [demo.accountMenuOpen, isOpen, onClose, open, shouldDismiss]);

  const visible = !shouldDismiss && isOpen;
  if (!visible) return null;

  return <OpenAccountMenuPopover openPrCount={props.openPrCount} onClose={onClose} demo={demo} />;
}

function OpenAccountMenuPopover(props: {
  readonly onClose: () => void;
  readonly openPrCount?: number;
  readonly demo: ReturnType<typeof useMobilePreviewDemoState>;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const selectTab = useSelectWorkspaceTab();
  const workspace = useWorkspaceState();
  const fleetUi = useFleetUiState();
  const fleetCounts = useFleetMachineCountsForEnvironments(workspace.environments, {
    visible: !props.demo.enabled,
  });
  const [pickingMediaMachine, setPickingMediaMachine] = useState(false);
  const { onClose, demo } = props;

  const pairedCount = demo.enabled ? demo.machineCount : fleetCounts.pairedTotal;
  const pairedOnlineCount = demo.enabled ? demo.onlineMachineCount : fleetCounts.pairedOnline;
  const hasRelayedFleet = !demo.enabled && fleetCounts.fleetTotal > pairedCount;
  const selectedMediaEnvironment = demo.enabled
    ? null
    : fleetUi.selectedEnvironmentId !== null
      ? (workspace.environments.find((env) => env.environmentId === fleetUi.selectedEnvironmentId) ??
        null)
      : workspace.environments.length === 1
        ? (workspace.environments[0] ?? null)
        : null;
  const hasMediaMachines = !demo.enabled && workspace.environments.length > 0;
  const displayName = demo.enabled ? demo.accountName : gt("GOAT");
  const machineStatus =
    pairedCount === 0 && (demo.enabled || fleetCounts.fleetTotal === 0)
      ? gt("No hosts paired")
      : hasRelayedFleet
        ? gt("{online} of {total} fleet machines online", {
            online: fleetCounts.fleetOnline,
            total: fleetCounts.fleetTotal,
          })
        : gt("{total, plural, one {{online} of # paired host online} other {{online} of # paired hosts online}}", {
            online: pairedOnlineCount,
            total: pairedCount,
          });
  const demoSubtitle = `${demo.accountEmail} · ${pairedCount} machines`;
  const prBadge = demo.enabled ? demo.openPrCount : (props.openPrCount ?? 0);
  const initial = displayName.trim().charAt(0).toUpperCase() || "G";

  const closeAll = () => {
    setPickingMediaMachine(false);
    if (demo.accountMenuOpen) {
      setMobilePreviewDemoState({ accountMenuOpen: false });
    }
    props.onClose();
  };

  const runAction = (action: () => void) => {
    closeAll();
    action();
  };

  const handleOpenMediaStudio = () => {
    if (selectedMediaEnvironment !== null) {
      runAction(() =>
        openMobileMediaStudio({ environmentId: selectedMediaEnvironment.environmentId }),
      );
      return;
    }
    if (workspace.environments.length > 0) {
      setPickingMediaMachine(true);
    }
  };

  const openSettingsRoot = () => {
    if (Platform.OS === "android") {
      navigation.navigate("Settings");
      return;
    }
    selectTab("settings");
  };

  return (
    <AdaptiveSheetContainer
      layout="window"
      transparent
      visible
      animationType="fade"
      statusBarTranslucent
      navigationBarTranslucent
      onRequestClose={closeAll}
    >
      {/* Keep the popover card a sibling of the full-screen backdrop Pressable: on iOS, an
          accessible Pressable collapses its entire subtree into one element and hides all 5 rows. */}
      <View className="flex-1" accessibilityViewIsModal>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Close account menu")}
          onPress={closeAll}
          style={StyleSheet.absoluteFill}
          className="bg-backdrop"
        />
        <View
          pointerEvents="box-none"
          style={{
            paddingTop: Math.max(insets.top, 16) + 52,
            paddingHorizontal: 16,
          }}
        >
          <View style={{ maxWidth: 310, width: "100%" }}>
            <GlassSurface
              className="border border-border bg-card"
              fallbackClassName="bg-card"
              style={{
                borderRadius: 24,
              }}
            >
              <View className="flex-row items-center gap-3 border-b border-border px-4 py-3.5">
                <View className="size-10 items-center justify-center rounded-full bg-primary">
                  <Text className="font-goat-semibold text-base text-primary-foreground">
                    {initial}
                  </Text>
                </View>
                <View className="min-w-0 flex-1">
                  <Text
                    numberOfLines={1}
                    className="font-goat-semibold text-[15px] text-foreground"
                  >
                    {displayName}
                  </Text>
                  <Text
                    tabular
                    numberOfLines={1}
                    className="mt-0.5 text-xs text-foreground-muted"
                  >
                    {demo.enabled ? demoSubtitle : machineStatus}
                  </Text>
                </View>
              </View>

              {pickingMediaMachine ? (
                <View className="py-1" testID="account-menu-media-machine-picker">
                  <AccountMenuRow
                    icon="chevron.left"
                    label={gt("Back")}
                    onPress={() => setPickingMediaMachine(false)}
                  />
                  {workspace.environments.map((env) => (
                    <AccountMenuRow
                      key={env.environmentId}
                      icon="desktopcomputer"
                      label={env.environmentLabel || env.environmentId}
                      onPress={() =>
                        runAction(() =>
                          openMobileMediaStudio({ environmentId: env.environmentId }),
                        )
                      }
                    />
                  ))}
                </View>
              ) : (
                <>
                  <View className="border-b border-border py-1">
                    <AccountMenuRow
                      icon="person.crop.circle"
                      label={gt("Account")}
                      onPress={() => runAction(() => openSettings(navigation, "SettingsAccount"))}
                    />
                    <AccountMenuRow
                      icon="desktopcomputer"
                      label={gt("Paired hosts")}
                      badge={pairedCount > 0 ? pairedCount : null}
                      onPress={() =>
                        runAction(() => openSettings(navigation, "SettingsEnvironments"))
                      }
                    />
                    <AccountMenuRow
                      icon="arrow.triangle.pull"
                      label={gt("Pull requests")}
                      badge={prBadge > 0 ? prBadge : null}
                      onPress={() => runAction(() => navigation.navigate("PullRequests"))}
                    />
                    {hasMediaMachines ? (
                      <AccountMenuRow
                        icon="photo.on.rectangle"
                        label={gt("Media Studio")}
                        badge={
                          workspace.environments.length > 1 && selectedMediaEnvironment
                            ? selectedMediaEnvironment.environmentLabel || null
                            : null
                        }
                        onPress={handleOpenMediaStudio}
                      />
                    ) : null}
                    <AccountMenuRow
                      icon="chart.bar.xaxis"
                      label={gt("Usage")}
                      onPress={() => runAction(() => openSettings(navigation, "SettingsUsage"))}
                    />
                  </View>

                  <View className="py-1">
                    <AccountMenuRow
                      icon="gearshape"
                      label={gt("Settings")}
                      onPress={() => runAction(openSettingsRoot)}
                    />
                    <AccountMenuRow
                      icon="qrcode.viewfinder"
                      label={gt("Pair a machine")}
                      onPress={() =>
                        runAction(() => openSettings(navigation, "SettingsEnvironmentNew"))
                      }
                    />
                  </View>
                </>
              )}
            </GlassSurface>
          </View>
        </View>
      </View>
    </AdaptiveSheetContainer>
  );
}

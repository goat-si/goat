import { useNavigation } from "@react-navigation/native";
import { Modal, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { useWorkspaceState } from "../../state/workspace";
import { useMobilePreviewDemoState, setMobilePreviewDemoState } from "../showcase/mobilePreviewDemo";
import { openSettings } from "../settings/settings-navigation";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";

export function AccountAvatarButton(props: {
  readonly label?: string;
  readonly onPress: () => void;
}) {
  const initial = (props.label?.trim().charAt(0) || "G").toUpperCase();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel="Account menu"
      onPress={props.onPress}
      hitSlop={6}
      className="size-[38px] items-center justify-center rounded-full bg-primary active:opacity-80"
    >
      <Text className="font-goat-bold text-base text-primary-foreground">{initial}</Text>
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
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      onPress={props.onPress}
      className="min-h-[48px] flex-row items-center gap-3 px-4 py-3 active:bg-row-hover"
    >
      <SymbolView
        name={props.icon}
        size={19}
        tintColorClassName={props.danger ? "accent-danger-foreground" : "accent-icon"}
      />
      <Text
        className={
          props.danger
            ? "flex-1 font-goat-medium text-[15px] text-danger-foreground"
            : "flex-1 font-goat-medium text-[15px] text-foreground"
        }
      >
        {props.label}
      </Text>
      {props.badge !== undefined && props.badge !== null && props.badge !== 0 ? (
        <Text className="font-goat-medium text-sm text-foreground-muted">{String(props.badge)}</Text>
      ) : null}
      {!props.danger ? (
        <SymbolView name="chevron.right" size={12} tintColorClassName="accent-icon-muted" />
      ) : null}
    </Pressable>
  );
}

/**
 * Top-left account button menu (GOAT 2 Part 9 board A3):
 * Account header + Machines/Pairing + Pull requests + Usage + Settings + Help.
 */
export function AccountMenuPopover(props: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly openPrCount?: number;
}) {
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const selectTab = useSelectWorkspaceTab();
  const workspace = useWorkspaceState();
  const demo = useMobilePreviewDemoState();

  const visible = props.open || demo.accountMenuOpen;
  if (!visible) return null;

  const machineCount = demo.enabled ? demo.machineCount : workspace.environments.length;
  const onlineCount = demo.enabled
    ? demo.onlineMachineCount
    : workspace.environments.filter((env) => env.connectionState === "connected").length;
  const displayName = demo.enabled ? demo.accountName : "GOAT Account";
  const subtitle = demo.enabled
    ? `${demo.accountEmail} · ${machineCount} machines`
    : machineCount === 0
      ? "No machines paired"
      : `${onlineCount} of ${machineCount} machine${machineCount === 1 ? "" : "s"} online`;
  const prBadge = demo.enabled ? demo.openPrCount : (props.openPrCount ?? 0);
  const initial = displayName.trim().charAt(0).toUpperCase() || "G";

  const closeAll = () => {
    if (demo.accountMenuOpen) {
      setMobilePreviewDemoState({ accountMenuOpen: false });
    }
    props.onClose();
  };

  const runAction = (action: () => void) => {
    closeAll();
    action();
  };

  return (
    <Modal
      transparent
      visible={visible}
      animationType="fade"
      statusBarTranslucent
      onRequestClose={closeAll}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Close account menu"
        onPress={closeAll}
        className="flex-1"
        style={{ backgroundColor: "rgba(0,0,0,0.22)" }}
      >
        <View
          pointerEvents="box-none"
          style={{
            paddingTop: Math.max(insets.top, 16) + 52,
            paddingHorizontal: 16,
          }}
        >
          <Pressable
            onPress={(event) => event.stopPropagation()}
            style={{ maxWidth: 310, width: "100%" }}
          >
            <GlassSurface
              className="border border-border bg-card"
              fallbackClassName="bg-card"
              style={{
                borderRadius: 24,
              }}
            >
              <View className="flex-row items-center gap-3 border-b border-border px-4 py-3.5">
                <View className="size-10 items-center justify-center rounded-full bg-primary">
                  <Text className="font-goat-bold text-base text-primary-foreground">
                    {initial}
                  </Text>
                </View>
                <View className="min-w-0 flex-1">
                  <Text numberOfLines={1} className="font-goat-bold text-[15px] text-foreground">
                    {displayName}
                  </Text>
                  <Text numberOfLines={1} className="text-xs text-foreground-muted">
                    {subtitle}
                  </Text>
                </View>
              </View>

              <View className="border-b border-border py-1">
                <AccountMenuRow
                  icon="desktopcomputer"
                  label="Machines & Pairing"
                  badge={machineCount > 0 ? machineCount : null}
                  onPress={() => runAction(() => openSettings(navigation, "SettingsEnvironments"))}
                />
                <AccountMenuRow
                  icon="arrow.triangle.pull"
                  label="Pull requests"
                  badge={prBadge > 0 ? prBadge : null}
                  onPress={() => runAction(() => navigation.navigate("PullRequests"))}
                />
                <AccountMenuRow
                  icon="chart.bar.xaxis"
                  label="Usage"
                  onPress={() => runAction(() => openSettings(navigation, "SettingsUsage"))}
                />
              </View>

              <View className="border-b border-border py-1">
                <AccountMenuRow
                  icon="gearshape"
                  label="Settings"
                  onPress={() => runAction(() => selectTab("settings"))}
                />
                <AccountMenuRow
                  icon="questionmark.circle"
                  label="Help & Diagnostics"
                  onPress={() => runAction(() => openSettings(navigation, "SettingsAbout"))}
                />
              </View>

              <View className="py-1">
                <AccountMenuRow
                  icon="qrcode.viewfinder"
                  label="Pair a machine"
                  onPress={() =>
                    runAction(() => openSettings(navigation, "SettingsEnvironmentNew"))
                  }
                />
              </View>
            </GlassSurface>
          </Pressable>
        </View>
      </Pressable>
    </Modal>
  );
}

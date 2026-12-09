import { useSafeGT } from "../../i18n/safeGT";
import { SheetCloseButton } from "../../components/ui/SheetHeader";
import { Button } from "../../components/ui/Button";
import * as Dialog from "../../components/ui/Dialog";
import {
  deviceToolVersionLabels,
  deviceToolUpdateOwnership,
  deviceToolUpdatePolicy,
} from "@goat/client-runtime/state/device";
import { useIsFocused, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import { useEffect, useRef, useState, type RefObject } from "react";
import * as Haptics from "expo-haptics";
import { Accelerometer } from "expo-sensors";
import { Pressable, StatusBar, View } from "react-native";
import Animated, { FadeIn, FadeOut, ReduceMotion } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText } from "../../components/ui/AppText";
import { ControlPill } from "../../components/ui/ControlPill";
import { Menu } from "../../components/ui/Menu";
import { GlassSurface } from "../../components/ui/GlassSurface";
import {
  androidHeaderMenuActions,
  findHeaderMenuAction,
} from "../../components/ui/headerMenu.android";
import type { AppBarMenuItem } from "../../components/ui/AppBar.types";
import { useAppForeground } from "../../lib/appState";
import { useHardwareBack } from "../../lib/backHandler";
import { deriveBottomControlInsets } from "../../lib/reserved-regions";
import { useNativeColumnLayoutMetrics } from "../../native/native-layout-metrics";
import { uuidv4 } from "../../lib/uuid";
import { deviceEnvironment, useDeviceHubAccess } from "../../state/device";
import { useEnvironmentQuery } from "../../state/query";
import { usePreparedConnection } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import {
  liveAccessOffMessage,
  liveAccessPreviewGate,
  liveAccessViewOnlyMessage,
} from "../settings/remoteLiveAccess/remoteLiveAccess.logic";
import { useRemoteLiveAccess } from "../settings/remoteLiveAccess/useRemoteLiveAccess";
import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import { DeviceStreamWebView, type DeviceStreamRef } from "./DeviceStreamWebView";
import { PhysicalIosDevicePreview } from "./PhysicalIosDevicePreview";
import {
  selectedThreadDevicePreview,
  threadDevicePreviews,
  type ThreadDevicePreview,
} from "./threadDevicePreviews";
import * as Option from "effect/Option";
import { createShakeDetector } from "./shakeDetector";

const OVERLAY_ENTERING = FadeIn.duration(160).reduceMotion(ReduceMotion.System);
const OVERLAY_EXITING = FadeOut.duration(120).reduceMotion(ReduceMotion.System);

type DevicePreviewRouteScreenProps = StaticScreenProps<{
  readonly environmentId: string;
  readonly threadId: string;
  readonly deviceKey?: string;
}>;

export function DevicePreviewRouteScreen({ route }: DevicePreviewRouteScreenProps) {
  const navigation = useNavigation();
  const onClose = () => navigation.goBack();
  const { environmentId, threadId } = route.params;
  const isBlankLink = environmentId.trim().length === 0 || threadId.trim().length === 0;
  useEffect(() => {
    if (isBlankLink) onClose();
  }, [isBlankLink, onClose]);
  if (isBlankLink) return null;
  return (
    <DevicePreviewScreen
      environmentId={EnvironmentId.make(environmentId)}
      threadId={ThreadId.make(threadId)}
      initialDeviceKey={route.params.deviceKey}
      onClose={onClose}
    />
  );
}

export function DevicePreviewScreen({
  environmentId,
  threadId,
  onClose,
  onMaximize,
  initialDeviceKey,
}: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly onClose: () => void;
  readonly onMaximize?: (deviceKey: string | null) => void;
  readonly initialDeviceKey?: string;
}) {
  const gt = useSafeGT();
  const embedded = onMaximize !== undefined;
  const insets = useSafeAreaInsets();
  // NativeColumnContent already insets the sides, so only a book fold moves the reveal handle.
  const handleBounds = deriveBottomControlInsets(useNativeColumnLayoutMetrics());
  const { themeVariables } = useAppearancePreferences();
  const focused = useIsFocused();
  const foreground = useAppForeground();
  const [selectedKey, setSelectedKey] = useState<string | null>(initialDeviceKey ?? null);
  const [inputConnected, setInputConnected] = useState(false);
  const [streamAttempt, setStreamAttempt] = useState(0);
  const [shuttingDown, setShuttingDown] = useState(false);
  const [controlsVisible, setControlsVisible] = useState(true);
  const retryHost = useAtomCommand(deviceEnvironment.list);
  const shutdown = useAtomCommand(deviceEnvironment.shutdown, { reportFailure: false });
  const streamRef = useRef<DeviceStreamRef>(null);
  const state = useEnvironmentQuery(deviceEnvironment.state({ environmentId, input: {} }));
  const previews = threadDevicePreviews(state.data, threadId);
  const preview = selectedThreadDevicePreview(previews, selectedKey);
  // The paired host's own devices follow its remote live access; another machine's refuse on their own.
  const remoteThread = decodeRemoteMachineThreadId(threadId) !== null;
  const liveAccess = liveAccessPreviewGate(
    useRemoteLiveAccess(environmentId, focused && foreground && !remoteThread),
    "devices",
    remoteThread,
  );
  const canControl = inputConnected && !liveAccess.viewOnly;
  // Off and view only both withhold control, and shutdown is not fenced by the host for a phone.
  const canManageDevice = liveAccess.blockReason === null && !liveAccess.viewOnly;
  const onInputConnected = async (connected: boolean) => {
    setInputConnected(connected);
    if (!connected) setControlsVisible(true);
  };
  useEffect(() => {
    if (focused && state.data !== null && previews.length === 0) onClose();
  }, [focused, state.data, previews.length, onClose]);
  useEffect(() => {
    if (!focused || !foreground || embedded) return;
    const shaken = createShakeDetector();
    Accelerometer.setUpdateInterval(50);
    const subscription = Accelerometer.addListener((sample) => {
      if (!shaken({ ...sample, timestamp: sample.timestamp * 1000 })) return;
      void Haptics.selectionAsync();
      setControlsVisible((visible) => !visible);
    });
    return () => subscription.remove();
  }, [focused, foreground, embedded]);
  useHardwareBack(!controlsVisible, () => {
    setControlsVisible(true);
    return true;
  });

  const shutDownDevice = async () => {
    if (!preview || shuttingDown || !canManageDevice) return;
    setShuttingDown(true);
    const result = await shutdown({
      environmentId,
      input: {
        hostId: preview.session.hostId,
        deviceId: preview.session.deviceId,
        platform: preview.session.platform,
      },
    }).finally(() => setShuttingDown(false));
    if (result._tag === "Failure") {
      Dialog.alert(gt("Could not shut down device"), String(Cause.squash(result.cause)));
    }
  };

  const controls: AppBarMenuItem[] = [
    ...(state.data?.hosts
      .filter(
        (host) =>
          state.data?.supportsHostRetry && state.data.hostStatuses[host.id]?.status === "failed",
      )
      .map((host) => ({
        id: `retry-${host.id}`,
        title: gt("Retry {label}", { label: host.label }),
        icon: "arrow.clockwise" as const,
        onPress: () => {
          void retryHost({ environmentId, input: { retryHostId: host.id } });
        },
      })) ?? []),
    ...(state.data?.supportsToolInspection
      ? [
          {
            id: "check-device-tools",
            title: gt("Check device tool versions"),
            icon: "arrow.clockwise" as const,
            onPress: () => {
              void retryHost({ environmentId, input: { inspectOnly: true } });
            },
          },
        ]
      : []),
    {
      id: "device-tools",
      title: gt("Device tool versions"),
      icon: "info.circle",
      onPress: () =>
        Dialog.alert(
          gt("Device tool versions"),
          deviceToolUpdateOwnership +
            "\n\n" +
            deviceToolUpdatePolicy(
              state.data?.hosts.find((host) => host.id === preview?.session.hostId)?.tools,
            ) +
            "\n\n" +
            deviceToolVersionLabels(
              state.data?.hosts.find((host) => host.id === preview?.session.hostId)?.tools,
            ).join("\n") +
            "\n" +
            (state.data?.hosts.find((host) => host.id === preview?.session.hostId)
              ?.toolInspectionError ??
              state.data?.hostStatuses[preview?.session.hostId ?? ""]?.detail ??
              ""),
        ),
    },
    {
      id: "reload",
      title: gt("Reload stream"),
      icon: "arrow.clockwise" as const,
      disabled: !preview || shuttingDown,
      onPress: () => {
        setInputConnected(false);
        setStreamAttempt((attempt) => attempt + 1);
      },
    },
    ...(preview?.capabilities.canBack
      ? [
          {
            id: "back",
            title: gt("Back"),
            icon: "arrow.left",
            disabled: !canControl,
            onPress: () => streamRef.current?.back(),
          },
        ]
      : []),
    {
      id: "app-switcher",
      title: gt("App switcher"),
      icon: "square.on.square",
      disabled: !canControl,
      onPress: () => streamRef.current?.appSwitcher(),
    },
    ...(preview?.capabilities.canRotate
      ? [
          {
            id: "rotate",
            title: gt("Rotate device"),
            icon: "arrow.clockwise" as const,
            disabled: !canControl,
            onPress: () => streamRef.current?.rotate(),
          },
        ]
      : []),
    ...(preview?.capabilities.canShutdown
      ? [
          {
            id: "shutdown",
            title: shuttingDown ? gt("Shutting down…") : gt("Shut down device"),
            icon: "power",
            disabled: !preview || shuttingDown || !canManageDevice,
            onPress: () => void shutDownDevice(),
          },
        ]
      : []),
  ];
  const pressHome = () => streamRef.current?.home();
  const menuItems: AppBarMenuItem[] = [
    ...(previews.length > 1
      ? [
          {
            id: "devices",
            title: gt("Devices"),
            inline: true,
            items: previews.map((device) => ({
              id: device.key,
              title: device.name,
              subtitle: device.description,
              selected: device.key === preview?.key,
              onPress: () => setSelectedKey(device.key),
            })),
          },
        ]
      : []),
    ...controls,
  ];
  return (
    <View className="flex-1" style={{ backgroundColor: themeVariables["--color-sheet-solid"] }}>
      {!embedded ? <StatusBar hidden animated /> : null}
      {embedded ? (
        <View
          className="flex-row items-center gap-1 px-2 pb-2"
          style={{ paddingTop: Math.max(insets.top, 8) }}
        >
          <SheetCloseButton accessibilityLabel={gt("Close device preview")} onClose={onClose} />
          <AppText numberOfLines={1} className="min-w-0 flex-1 font-goat-medium text-sm">
            {preview?.name ?? gt("Devices")}
          </AppText>
          <ControlPill
            accessibilityLabel={gt("Maximize device")}
            icon="arrow.up.left.and.arrow.down.right"
            onPress={() => onMaximize(preview?.key ?? null)}
          />
        </View>
      ) : null}
      {preview && focused && foreground && liveAccess.blockReason === null ? (
        <View className="flex-1" pointerEvents={liveAccess.viewOnly ? "none" : "auto"}>
          <OpenDevicePreview
            key={`${preview.key}:${streamAttempt}`}
            environmentId={environmentId}
            preview={preview}
            streamRef={streamRef}
            onInputConnected={onInputConnected}
          />
        </View>
      ) : (
        <View className="flex-1 items-center justify-center gap-4 px-6">
          {liveAccess.blockReason !== null ? (
            <AppText testID="device-live-access-off" className="text-center text-sm text-foreground-muted">
              {liveAccessOffMessage("devices", gt)}
            </AppText>
          ) : state.error ? (
            <>
              <AppText selectable className="text-center text-sm text-foreground-muted">
                {state.error}
              </AppText>
              <View className="items-center">
                <Button label={gt("Retry")} tone="secondary" onPress={state.refresh} />
              </View>
            </>
          ) : focused && foreground ? (
            <AppActivityIndicator color={themeVariables["--color-icon"]} />
          ) : null}
        </View>
      )}
      {liveAccess.viewOnly ? (
        <View testID="device-live-access-view-only" className="border-t border-border bg-card px-3 py-2">
          <AppText className="text-xs text-foreground-muted">
            {liveAccessViewOnlyMessage("devices", gt)}
          </AppText>
        </View>
      ) : null}
      {embedded ? (
        <View
          className="flex-row items-center justify-center gap-2 px-3 py-2"
          style={{ paddingBottom: Math.max(insets.bottom, 8) }}
        >
          <ControlPill
            accessibilityLabel={gt("Home")}
            icon="house"
            disabled={!canControl}
            onPress={pressHome}
          />
          <DeviceOptionsMenu items={menuItems} />
        </View>
      ) : controlsVisible ? (
        <Animated.View
          entering={OVERLAY_ENTERING}
          exiting={OVERLAY_EXITING}
          pointerEvents="box-none"
          className="absolute inset-0"
        >
          {inputConnected ? (
            <Pressable
              accessibilityLabel={gt("Hide device controls")}
              className="absolute inset-0 bg-black/30"
              onPress={() => setControlsVisible(false)}
            />
          ) : null}
          <View className="px-3" style={{ paddingTop: Math.max(insets.top, 12) }}>
            <GlassSurface className="flex-row items-center gap-1 p-1">
              <SheetCloseButton accessibilityLabel={gt("Close device preview")} onClose={onClose} />
              <AppText numberOfLines={1} className="flex-1 text-center font-goat-medium text-base">
                {preview?.name ?? gt("Devices")}
              </AppText>
              <ControlPill
                accessibilityLabel={gt("Home")}
                icon="house"
                disabled={!canControl}
                onPress={pressHome}
              />
              <DeviceOptionsMenu items={menuItems} />
            </GlassSurface>
          </View>
        </Animated.View>
      ) : (
        <View
          pointerEvents="box-none"
          className="absolute self-center"
          style={{
            top: Math.max(insets.top, 12),
            transform: [{ translateX: (handleBounds.left - handleBounds.right) / 2 }],
          }}
        >
          <GlassSurface className="flex-row items-center gap-1 p-1">
            <SheetCloseButton accessibilityLabel={gt("Close device preview")} onClose={onClose} />
            <ControlPill
              accessibilityLabel={gt("Show device controls")}
              icon="chevron.down"
              onPress={() => setControlsVisible(true)}
            />
          </GlassSurface>
        </View>
      )}
    </View>
  );
}

function DeviceOptionsMenu({ items }: { readonly items: ReadonlyArray<AppBarMenuItem> }) {
  const gt = useSafeGT();
  return (
    <Menu
      actions={androidHeaderMenuActions(items)}
      isAnchoredToRight
      title={gt("Device options")}
      onPressAction={({ nativeEvent }) => {
        const action = findHeaderMenuAction(items, nativeEvent.event);
        if (action && !action.disabled) action.onPress();
      }}
    >
      <Pressable
        accessibilityLabel={gt("Device options")}
        accessibilityRole="button"
        className="size-[44px] items-center justify-center rounded-full bg-subtle"
      >
        <SymbolView name="ellipsis" size={18} tintColorClassName="accent-icon" />
      </Pressable>
    </Menu>
  );
}

function OpenDevicePreview({
  environmentId,
  preview,
  streamRef,
  onInputConnected,
}: {
  readonly environmentId: EnvironmentId;
  readonly preview: ThreadDevicePreview;
  readonly streamRef: RefObject<DeviceStreamRef | null>;
  readonly onInputConnected: (connected: boolean) => Promise<void>;
}) {
  const gt = useSafeGT();
  const { session } = preview;
  const { themeVariables } = useAppearancePreferences();
  const [viewer] = useState(uuidv4);
  const prepared = usePreparedConnection(environmentId);
  const { access, error, refresh } = useDeviceHubAccess(environmentId, session.hostId, viewer);
  const onUnauthorized = async () => refresh();
  if (preview.capabilities.isPhysicalIos) {
    const httpBase =
      access?.httpBase ?? (Option.isSome(prepared) ? prepared.value.httpBaseUrl : null);
    const authToken =
      Option.isSome(prepared) && prepared.value.httpAuthorization?._tag === "Bearer"
        ? prepared.value.httpAuthorization.token
        : null;
    if (httpBase && /^https?:\/\//iu.test(httpBase)) {
      const penTarget =
        Option.isSome(prepared) && prepared.value.target?._tag === "Goat2PenConnectionTarget"
          ? prepared.value.target
          : undefined;
      return (
        <PhysicalIosDevicePreview
          ref={streamRef}
          environmentId={environmentId}
          target={penTarget}
          httpBase={httpBase}
          deviceId={session.deviceId}
          authToken={authToken}
          query={access?.query}
          credentials={access?.credentials ?? authToken === null}
          background={themeVariables["--color-sheet-solid"]}
          onUnauthorized={onUnauthorized}
          onInputConnected={onInputConnected}
        />
      );
    }
  }
  return access ? (
    <DeviceStreamWebView
      ref={streamRef}
      access={access}
      platform={session.platform}
      deviceId={session.deviceId}
      physical={preview.physical}
      colors={{
        background: themeVariables["--color-sheet-solid"],
        foreground: themeVariables["--color-foreground"],
        muted: themeVariables["--color-foreground-muted"],
        buttonBackground: themeVariables["--color-secondary"],
        buttonForeground: themeVariables["--color-secondary-foreground"],
        buttonBorder: themeVariables["--color-secondary-border"],
      }}
      onUnauthorized={onUnauthorized}
      onInputConnected={onInputConnected}
    />
  ) : (
    <View className="flex-1 items-center justify-center gap-4 px-6">
      {error ? (
        <>
          <AppText selectable className="text-center text-sm text-foreground-muted">
            {error}
          </AppText>
          <View className="items-center">
            <Button label={gt("Retry")} tone="secondary" onPress={refresh} />
          </View>
        </>
      ) : (
        <>
          <AppActivityIndicator color={themeVariables["--color-icon"]} />
          <AppText className="text-sm text-foreground-muted">{gt("Connecting to device...")}</AppText>
        </>
      )}
    </View>
  );
}

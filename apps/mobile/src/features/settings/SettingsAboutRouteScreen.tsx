import * as Dialog from "../../components/ui/Dialog";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import * as Application from "expo-application";
import Constants from "expo-constants";
import { BRAND_CHANNEL_LABEL } from "@goat2/client/brand-channels";
import { MOBILE_APP_IDENTITY } from "@goat2/client/mobile-app-identity";
import { settlePromise } from "@goat2/client-runtime/state/runtime";
import { lazy, Suspense, useRef, useState } from "react";
import { Linking, Platform, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { resolveMobileBrandChannel } from "../../lib/mobileBranding";
import { useDeadlinePassed } from "../../lib/clock";
import { useGT } from "../../i18n/I18nProvider";
import {
  type AppUpdateCheckState,
  isAppUpdateCheckAvailable,
  isAppUpdatePending,
  runAppUpdateCheck,
} from "../updates/app-updates";
import { isAndroidSelfUpdateBuildEnabled } from "../../lib/androidSelfUpdate";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsStatusPill } from "./components/SettingsStatusPill";
import { ExperimentalTransportSection } from "./ExperimentalTransportSection";

const AndroidApkUpdateRow = lazy(async () => ({
  default: (await import("../updates")).AndroidApkUpdateRow,
}));

export function SettingsAboutRouteScreen() {
  const gt = useGT();
  const insets = useSafeAreaInsets();

  return (
    <SettingsScreen title={gt("About GOAT 2")}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
      >
        <AppSettingsSection />
        <ExperimentalTransportSection />
      </ScrollView>
    </SettingsScreen>
  );
}

function AppSettingsSection() {
  const gt = useGT();
  const [checkState, setCheckState] = useState<{
    readonly state: AppUpdateCheckState;
    // "Up to date" is a confirmation that fades back to idle.
    readonly settledUntil: number | null;
  }>(() => ({ state: isAppUpdatePending() ? "ready" : "idle", settledUntil: null }));
  const confirmationExpired = useDeadlinePassed(checkState.settledUntil);
  const updateState =
    checkState.state === "current" && confirmationExpired ? "idle" : checkState.state;
  const updateInFlight = useRef(false);
  const productionAppId = Platform.select({
    ios: MOBILE_APP_IDENTITY.production.iosBundleIdentifier,
    android: MOBILE_APP_IDENTITY.production.androidPackage,
  });
  const betaChannel = Platform.select({
    ios: { label: "TestFlight", url: "https://testflight.apple.com/join/zJ5YWq8h" },
    android: {
      label: "Firebase App Distribution",
      url: "https://appdistribution.firebase.dev/i/b6f930a2e01c9f53",
    },
  });

  const version = Constants.expoConfig?.version ?? "0.0.0";
  // Match app.config.ts's production fallback to avoid mislabeling builds as development.
  const variant = (Constants.expoConfig?.extra?.appVariant as string | undefined) ?? "production";
  const variantLabel = BRAND_CHANNEL_LABEL[resolveMobileBrandChannel(variant)];
  const build = Application.nativeBuildVersion;
  const installedVersion = build ? `${version} (${build})` : version;
  const versionLabel = variantLabel ? `${installedVersion} · ${variantLabel}` : installedVersion;
  const updateCheckAvailable = isAppUpdateCheckAvailable();
  const busy =
    updateState === "checking" || updateState === "downloading" || updateState === "restarting";

  async function checkForUpdate(install = false) {
    // disabled updates next render; the ref blocks same-frame double taps.
    if (updateInFlight.current) return;
    updateInFlight.current = true;
    // Failures arrive through onFailure; the settled result only matters for unlocking.
    await settlePromise(() =>
      runAppUpdateCheck({
        applyMode: install ? "immediate" : "manual",
        onFailure: (message) => Dialog.alert(gt("Update failed"), message),
        onStateChange: (state) =>
          setCheckState({
            state,
            settledUntil: state === "current" ? Date.now() + 3000 : null,
          }),
      }),
    );
    updateInFlight.current = false;
  }

  const statusLabel =
    updateState === "checking"
      ? gt("Checking…")
      : updateState === "downloading"
        ? gt("Downloading…")
        : updateState === "ready"
          ? gt("Update ready")
          : updateState === "restarting"
            ? gt("Restarting…")
            : updateState === "current"
              ? gt("Up to date")
              : null;

  const versionRow = (
    <View className="min-h-14 flex-row items-center gap-3 px-4 py-3">
      <View className="size-6 items-center justify-center">
        <SymbolView
          name="info.circle"
          size={Platform.OS === "android" ? 24 : 22}
          tintColorClassName="accent-icon"
          type="monochrome"
          weight="regular"
        />
      </View>
      <Text textRole="body" className="min-w-0 flex-1 text-foreground">
        {gt("Version")}
      </Text>
      <View className="items-end gap-1">
        <Text textRole="footnote" className="text-foreground-muted">
          {versionLabel}
        </Text>
        {statusLabel ? (
          <SettingsStatusPill
            label={statusLabel}
            tone={updateState === "ready" ? "emphasis" : "neutral"}
          />
        ) : null}
      </View>
    </View>
  );

  return (
    <SettingsSection title={gt("App")}>
      <SettingsRow
        icon="internaldrive"
        label={gt("Storage on this device")}
        target="SettingsClientStorage"
      />
      <SettingsRow icon="stethoscope" label={gt("Diagnostics")} target="SettingsDiagnostics" />
      <SettingsRow
        icon="doc.on.doc"
        label={gt("Open source licenses")}
        target="SettingsOpenSourceLicenses"
      />
      <SettingsRow icon="doc.text" label={gt("Legal")} fullScreenTarget="SettingsLegal" />
      {versionRow}
      {isAndroidSelfUpdateBuildEnabled() ? (
        <Suspense fallback={null}>
          <AndroidApkUpdateRow />
        </Suspense>
      ) : null}
      {updateCheckAvailable ? (
        <SettingsRow
          icon="arrow.clockwise"
          label={gt("Check for app updates")}
          disabled={busy}
          onPress={() => void checkForUpdate()}
        />
      ) : null}
      {updateCheckAvailable && updateState === "ready" ? (
        <SettingsRow
          icon="arrow.down.circle"
          label={gt("Install app update")}
          disabled={busy}
          onPress={() => void checkForUpdate(true)}
        />
      ) : null}
      {productionAppId !== undefined &&
      Application.applicationId === productionAppId &&
      betaChannel ? (
        <SettingsRow
          icon="arrow.up.right"
          label={gt("Check beta builds")}
          value={betaChannel.label}
          onPress={() =>
            void Linking.openURL(betaChannel.url).catch(() =>
              Dialog.alert(gt("Could not open beta builds"), betaChannel.url),
            )
          }
        />
      ) : null}
    </SettingsSection>
  );
}

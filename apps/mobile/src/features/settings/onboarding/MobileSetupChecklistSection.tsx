import { useAtomSet, useAtomValue } from "@effect/atom-react";
import {
  deriveOnboardingChecklist,
  parseOnboardingCheckpoint,
  reconcileOnboardingCheckpoint,
  type OnboardingChecklistItem,
  type OnboardingChecklistStepId,
} from "@goat2/client";
import { useNavigation } from "@react-navigation/native";
import { AsyncResult } from "effect/reactivity";
import { useState } from "react";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../../components/ui/AppSymbol";
import { AppText as Text } from "../../../components/ui/AppText";
import { OnboardingDiagnosticsBanner } from "../../../components/ui/OnboardingDiagnosticsBanner";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import { useNotificationPermissionStatus } from "../../../lib/useNotificationPermissionStatus";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../../state/preferences";
import { useRemoteConnections } from "../../../state/use-remote-environment-registry";
import { useConnectionsReady } from "../../../state/workspace";
import type { SettingsSurfaceVisibility } from "../SettingsRouteScreen.logic";

function stepTitle(id: OnboardingChecklistStepId, gt: SafeGTFn): string {
  switch (id) {
    case "pair_machine":
      return gt("Pair a computer");
    case "verify_connection":
      return gt("Verify live connection");
    case "notifications":
      return gt("Enable notifications");
    case "account":
      return gt("Sign in to GOAT Account");
    case "providers":
      return gt("Connect an AI provider");
    case "computer_use":
      return gt("Set up Computer Use");
  }
}

function stepDescription(id: OnboardingChecklistStepId, gt: SafeGTFn): string {
  switch (id) {
    case "pair_machine":
      return gt("Scan a QR code or paste a link from GOAT on your computer.");
    case "verify_connection":
      return gt("Confirm your paired computer is online and reachable.");
    case "notifications":
      return gt("Receive alerts when an agent finishes or needs your input.");
    case "account":
      return gt("Sync paired machines over relay and manage account settings.");
    case "providers":
      return gt("Configure provider accounts on your connected host.");
    case "computer_use":
      return gt("Configure desktop automation on your host computer.");
  }
}

function stepStatusLabel(status: OnboardingChecklistItem["status"], gt: SafeGTFn): string {
  switch (status) {
    case "done":
      return gt("Done");
    case "attention":
      return gt("Needs attention");
    case "skipped":
      return gt("Skipped");
    case "pending":
      return gt("Not set up");
  }
}

function stepIcon(status: OnboardingChecklistItem["status"]) {
  if (status === "done") return "checkmark.circle" as const;
  if (status === "attention") return "exclamationmark.circle" as const;
  if (status === "skipped") return "circle.dashed" as const;
  return "circle" as const;
}

export function MobileSetupChecklistSection(props: {
  readonly visibility: SettingsSurfaceVisibility;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const { connectedEnvironments, onReconnectEnvironment } = useRemoteConnections();
  const connectionsReady = useConnectionsReady();
  const [notificationStatus] = useNotificationPermissionStatus();
  const preferencesResult = useAtomValue(mobilePreferencesAtom);
  const updatePreferences = useAtomSet(updateMobilePreferencesAtom);
  const [reviewOpen, setReviewOpen] = useState(false);

  const preferences = AsyncResult.isSuccess(preferencesResult) ? preferencesResult.value : {};
  const dismissed = preferences.onboardingChecklistDismissed === true;
  const savedMachinesCount = connectedEnvironments.length;
  const onlineMachinesCount = connectedEnvironments.filter(
    (env) => env.connectionState === "connected",
  ).length;
  const erroredMachine = connectedEnvironments.find(
    (env) => env.connectionState === "error" && env.connectionError,
  );
  const notificationsReady =
    notificationStatus === "enabled" && preferences.goatBotLocalAlerts !== false;

  const checkpoint = parseOnboardingCheckpoint(preferences.onboardingCheckpointJson ?? null);
  const recovery = reconcileOnboardingCheckpoint(
    checkpoint,
    {
      signedIn: null,
      accountSkipped: null,
      identityConfirmed: null,
      hasConnectedProvider: null,
      pairedCount: connectionsReady ? savedMachinesCount : null,
      liveConnected: connectionsReady ? onlineMachinesCount > 0 : null,
      onboardingCompleted: null,
    },
    Date.now(),
  );

  const skippedSet = new Set(recovery.draft.skippedSteps ?? []);
  const checklist = deriveOnboardingChecklist({
    surface: "mobile",
    dismissed,
    steps: {
      pair_machine: {
        applicable: true,
        completed: savedMachinesCount > 0,
        skipped: skippedSet.has("pair_machine"),
      },
      verify_connection: {
        applicable: true,
        completed: onlineMachinesCount > 0,
        hasError: savedMachinesCount > 0 && onlineMachinesCount === 0 && Boolean(erroredMachine),
      },
      notifications: {
        applicable: props.visibility.showNotificationsRow,
        completed: notificationsReady,
        skipped: notificationStatus === "disabled" || skippedSet.has("notifications"),
      },
      account: {
        applicable: props.visibility.showAccountRow,
        completed: false,
        skipped: skippedSet.has("account"),
      },
      providers: {
        applicable: props.visibility.showServerSettingsSection,
        completed: false,
        skipped: skippedSet.has("providers"),
      },
      computer_use: {
        applicable: false,
        completed: false,
      },
    },
  });

  const openStep = (id: OnboardingChecklistStepId) => {
    switch (id) {
      case "pair_machine":
        navigation.navigate("SettingsEnvironmentNew", { intent: "hub" });
        return;
      case "verify_connection":
        navigation.navigate("SettingsEnvironments");
        return;
      case "notifications":
        navigation.navigate("SettingsNotifications");
        return;
      case "providers":
        navigation.navigate("SettingsProviderAccounts");
        return;
      case "account":
      case "computer_use":
        navigation.navigate("SettingsEnvironments");
        return;
    }
  };

  const isCollapsed = checklist.collapsed && !reviewOpen;

  const toggleCollapsed = () => {
    const collapseNext = !isCollapsed;
    setReviewOpen(!collapseNext);
    updatePreferences({ onboardingChecklistDismissed: collapseNext });
  };

  const resetRecovery = () => {
    updatePreferences({ onboardingCheckpointJson: null });
  };

  const progressText = checklist.allDone
    ? gt("All setup steps complete")
    : gt("{done} of {total} complete", {
        done: checklist.completedCount,
        total: checklist.totalCount,
      });

  return (
    <View className="gap-2">
      <View className="flex-row items-center justify-between gap-2 px-1">
        <View className="min-w-0 flex-1">
          <Text textRole="footnote" className="font-goat-medium text-foreground-muted">
            {gt("Setup checklist")}
          </Text>
          <Text tabular className="text-xs text-foreground-muted">
            {progressText}
          </Text>
        </View>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={isCollapsed ? gt("Show checklist") : gt("Hide checklist")}
          accessibilityState={{ expanded: !isCollapsed }}
          onPress={toggleCollapsed}
          className="min-h-11 items-center justify-center rounded-xl border border-border bg-grouped-card px-3 py-2 active:opacity-70"
        >
          <Text className="text-xs font-goat-medium text-foreground">
            {isCollapsed ? gt("Show checklist") : gt("Hide checklist")}
          </Text>
        </Pressable>
      </View>

      {!isCollapsed ? (
        <View className="gap-2">
          {recovery.action === "resume" ||
          recovery.action === "advance" ||
          recovery.action === "escape_hatch" ? (
            <View className="gap-2 rounded-2xl border border-border bg-card px-4 py-3">
              <Text className="text-xs text-foreground-muted">
                {recovery.action === "escape_hatch"
                  ? gt(
                      "Setup restarted several times on the same step. You can continue using Settings or reset saved progress.",
                    )
                  : gt(
                      "Previous setup progress was interrupted. Finish remaining steps below or reset progress.",
                    )}
              </Text>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Reset progress")}
                onPress={resetRecovery}
                className="min-h-11 self-start items-center justify-center rounded-xl border border-border bg-grouped-card px-3 py-2 active:opacity-70"
              >
                <Text className="text-xs font-goat-medium text-foreground">
                  {gt("Reset progress")}
                </Text>
              </Pressable>
            </View>
          ) : null}

          <View className="overflow-hidden rounded-[24px] bg-grouped-card">
            {checklist.items.map((item, index) => {
              const title = stepTitle(item.id, gt);
              const desc = stepDescription(item.id, gt);
              const statusText = stepStatusLabel(item.status, gt);
              return (
                <Pressable
                  key={item.id}
                  accessibilityRole="button"
                  accessibilityLabel={`${title}, ${statusText}`}
                  accessibilityHint={desc}
                  onPress={() => openStep(item.id)}
                  className={
                    index > 0
                      ? "min-h-13 flex-row items-center gap-3 border-t border-border px-4 py-3 active:opacity-70"
                      : "min-h-13 flex-row items-center gap-3 px-4 py-3 active:opacity-70"
                  }
                >
                  <SymbolView
                    name={stepIcon(item.status)}
                    size={18}
                    tintColorClassName={
                      item.status === "attention"
                        ? "accent-danger-foreground"
                        : item.status === "done"
                          ? "accent-foreground"
                          : "accent-icon-muted"
                    }
                    type="monochrome"
                  />
                  <View className="min-w-0 flex-1 gap-0.5">
                    <Text className="text-sm font-goat-medium text-foreground">{title}</Text>
                    <Text className="text-xs text-foreground-muted">{desc}</Text>
                  </View>
                  <Text
                    className={
                      item.status === "attention"
                        ? "text-xs font-goat-medium text-danger-foreground"
                        : "text-xs text-foreground-muted"
                    }
                  >
                    {statusText}
                  </Text>
                  <SymbolView
                    name="chevron.right"
                    size={13}
                    tintColorClassName="accent-chevron"
                    type="monochrome"
                  />
                </Pressable>
              );
            })}
          </View>

          {erroredMachine?.connectionError ? (
            <OnboardingDiagnosticsBanner
              error={erroredMachine.connectionError}
              stage="connection"
              onRetry={() => onReconnectEnvironment(erroredMachine.environmentId)}
              context={{ machine: erroredMachine.environmentLabel }}
            />
          ) : null}
        </View>
      ) : null}
    </View>
  );
}

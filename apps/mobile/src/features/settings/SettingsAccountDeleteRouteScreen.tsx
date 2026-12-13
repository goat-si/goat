// Settings › Account › Delete Account (GOAT 2 Mobile — Apple App Store 5.1.1(v) & Google Play User Data Policy).
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { useNavigation } from "@react-navigation/native";
import { useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, Pressable, Switch, TextInput, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { formatSettingsError } from "./components/settingsErrorCopy";

function deletionStepLabel(step: string, gt: SafeGTFn): string {
  switch (step) {
    case "cloud_account":
    case "delete_cloud_account":
    case "remote_delete":
      return gt("Cloud account");
    case "relay":
    case "relay_revoke":
    case "revoke_relay":
      return gt("Relay access");
    case "push_tokens":
    case "revoke_push_tokens":
      return gt("Push tokens");
    case "mesh_unbind":
    case "unbind_mesh":
      return gt("Mesh binding");
    case "local_logout":
    case "sign_out":
      return gt("Local session");
    default:
      return step.replace(/[_-]+/g, " ");
  }
}

function deletionStepStatusLabel(status: string, gt: SafeGTFn): string {
  switch (status) {
    case "ok":
    case "done":
    case "completed":
    case "succeeded":
      return gt("Done");
    case "skipped":
      return gt("Skipped");
    case "pending":
    case "in_progress":
      return gt("In progress");
    case "failed":
    case "error":
      return gt("Failed");
    default:
      return status.replace(/[_-]+/g, " ");
  }
}
import { useEnvironments } from "../../state/environments";
import { isGoat2PenTarget } from "./SettingsRouteScreen.logic";
import { SettingsScreen } from "./components/SettingsScreen";
import {
  DELETE_ACCOUNT_CONFIRM_PHRASE,
  cacheMobileAccountStatus,
  deleteMobileAccount,
  fetchMobileAccountStatus,
  runMobileAccountEnvironmentCleanup,
  setMobileAccountDeletedNotice,
  useMobileAccountUiState,
  type MobileDeleteAccountStep,
} from "./goat2AccountClient";

export function SettingsAccountDeleteRouteScreen() {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const { environments } = useEnvironments();
  const uiState = useMobileAccountUiState();

  const goat2Envs = useMemo(() => environments.filter(isGoat2PenTarget), [environments]);
  const primaryEnv = useMemo(
    () => goat2Envs.find((env) => env.connection.phase === "connected") ?? goat2Envs[0] ?? null,
    [goat2Envs],
  );
  const target = (primaryEnv?.entry.target as Goat2PenConnectionTarget | undefined) ?? null;
  const status = primaryEnv ? (uiState.statusByEnv[primaryEnv.environmentId] ?? null) : null;

  const [acknowledged, setAcknowledged] = useState(false);
  const [typedEmail, setTypedEmail] = useState("");
  const [typedPhrase, setTypedPhrase] = useState("");
  const [busy, setBusy] = useState(false);
  const [inFlight, setInFlight] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [steps, setSteps] = useState<ReadonlyArray<MobileDeleteAccountStep>>(uiState.lastDeleteSteps);
  const pollTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (pollTimerRef.current !== null) {
        clearTimeout(pollTimerRef.current);
        pollTimerRef.current = null;
      }
    };
  }, []);

  const retryMode = status?.deletionPending === true;
  const expectedEmail = (status?.account?.email ?? "").trim();
  const requireEmail = !retryMode && expectedEmail.length > 0;
  const emailMatches =
    !requireEmail || typedEmail.trim().toLowerCase() === expectedEmail.toLowerCase();
  const phraseMatches = typedPhrase === DELETE_ACCOUNT_CONFIRM_PHRASE;
  const hasActiveRuns = typeof status?.activeRunsCount === "number" && status.activeRunsCount > 0;
  const canSubmit =
    primaryEnv !== null &&
    target !== null &&
    !busy &&
    !inFlight &&
    acknowledged &&
    emailMatches &&
    phraseMatches;

  const pollInFlightStatus = (attemptsLeft: number) => {
    if (!primaryEnv || !target) return;
    pollTimerRef.current = setTimeout(() => {
      pollTimerRef.current = null;
      if (!mountedRef.current) return;
      void fetchMobileAccountStatus(target)
        .then(async (latest) => {
          if (!mountedRef.current) return;
          cacheMobileAccountStatus(primaryEnv.environmentId, latest);
          if (!latest.deletionPending && !latest.authenticated) {
            setInFlight(false);
            setMobileAccountDeletedNotice(
              {
                environmentId: primaryEnv.environmentId,
                message: null,
                partialWarnings: [],
                meshStillBound: latest.meshBound,
              },
              steps,
            );
            await runMobileAccountEnvironmentCleanup(primaryEnv.environmentId);
            if (mountedRef.current && navigation.canGoBack()) navigation.goBack();
            return;
          }
          if (latest.deletionPending || attemptsLeft <= 1) {
            setInFlight(false);
            return;
          }
          pollInFlightStatus(attemptsLeft - 1);
        })
        .catch(() => {
          if (!mountedRef.current) return;
          if (attemptsLeft <= 1) {
            setInFlight(false);
          } else {
            pollInFlightStatus(attemptsLeft - 1);
          }
        });
    }, 2000);
  };

  const handleConfirmDelete = async () => {
    if (!canSubmit || !primaryEnv || !target) return;
    setBusy(true);
    setError(null);
    const request = requireEmail
      ? { confirmPhrase: typedPhrase, confirmEmail: typedEmail.trim() }
      : { confirmPhrase: typedPhrase };
    let outcome: Awaited<ReturnType<typeof deleteMobileAccount>> | null = null;
    let requestError: unknown = null;
    try {
      outcome = await deleteMobileAccount(target, request);
    } catch (err) {
      requestError = err;
    }
    if (!mountedRef.current) return;
    if (outcome === null) {
      setError(formatSettingsError(requestError, gt("Could not reach your paired computer.")));
      setBusy(false);
      return;
    }
    if (outcome.steps.length > 0) setSteps(outcome.steps);
    if (outcome.status) {
      cacheMobileAccountStatus(primaryEnv.environmentId, outcome.status);
    }

    if (outcome.deleted) {
      setMobileAccountDeletedNotice(
        {
          environmentId: primaryEnv.environmentId,
          message: outcome.message,
          partialWarnings: outcome.partialWarnings,
          meshStillBound: outcome.status?.meshBound === true,
        },
        outcome.steps,
      );
      await runMobileAccountEnvironmentCleanup(primaryEnv.environmentId);
      if (mountedRef.current && navigation.canGoBack()) navigation.goBack();
    } else if (outcome.inFlight) {
      setInFlight(true);
      setError(outcome.message ?? gt("Account deletion is still finishing. Checking live status…"));
      pollInFlightStatus(15);
    } else {
      setError(outcome.message ?? gt("Could not finish deleting your account. Please try again."));
    }
    if (mountedRef.current) setBusy(false);
  };

  return (
    <SettingsScreen title={retryMode ? gt("Complete account deletion") : gt("Delete account")}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        keyboardShouldPersistTaps="handled"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-4 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 28 }}
      >
        <View className="gap-2 rounded-2xl border border-danger-border bg-card p-4">
          <View className="flex-row items-center gap-2">
            <SymbolView
              name="exclamationmark.triangle"
              size={18}
              tintColorClassName="accent-danger-foreground"
            />
            <Text className="font-goat-semibold text-base text-danger-foreground">
              {gt("Before you delete")}
            </Text>
          </View>
          <Text className="text-sm text-foreground-muted">
            {retryMode
              ? gt("Your previous cloud account deletion did not finish. Confirm below to retry completing it.")
              : gt("Deleting your GOAT Cloud account is permanent and cannot be undone.")}
          </Text>
        </View>

        <View className="gap-2 rounded-2xl border border-border bg-card p-4">
          <Text className="font-goat-semibold text-sm text-foreground">
            {gt("Permanently deleted")}
          </Text>
          <Text className="text-xs text-foreground-muted">
            {gt("• GOAT Cloud account and linked sign-in identity")}
          </Text>
          <Text className="text-xs text-foreground-muted">
            {gt("• Early Access and managed E2EE relay entitlement")}
          </Text>
          <Text className="text-xs text-foreground-muted">
            {gt("• Remote push tokens and mesh account binding")}
          </Text>
          <Text className="text-xs text-foreground-muted">
            {gt("• Offline computers may keep local sessions until they reconnect or you sign out locally.")}
          </Text>
        </View>

        <View className="gap-2 rounded-2xl border border-border bg-card p-4">
          <Text className="font-goat-semibold text-sm text-foreground">
            {gt("Stays on your computer")}
          </Text>
          <Text className="text-xs text-foreground-muted">
            {gt("• Local projects and git repositories")}
          </Text>
          <Text className="text-xs text-foreground-muted">
            {gt("• Local thread history in ~/.goat2 (unless you delete local files separately)")}
          </Text>
        </View>

        {hasActiveRuns ? (
          <View className="gap-1.5 rounded-2xl border border-danger-border bg-card p-4">
            <Text className="font-goat-semibold text-sm text-danger-foreground">
              {gt("{count} active agent run(s) on this computer", { count: status?.activeRunsCount ?? 0 })}
            </Text>
            <Text className="text-xs text-foreground-muted">
              {gt("Active runs will keep working locally, but cloud relay and remote sync will disconnect immediately.")}
            </Text>
          </View>
        ) : null}

        <View className="gap-4 rounded-2xl border border-border bg-card p-4">
          <View className="flex-row items-center justify-between gap-3">
            <Text className="flex-1 text-sm text-foreground">
              {gt("I understand that deleting my GOAT Cloud account is permanent and cannot be undone.")}
            </Text>
            <Switch
              accessibilityLabel={gt("Confirm permanent account deletion")}
              value={acknowledged}
              disabled={busy || inFlight}
              onValueChange={setAcknowledged}
            />
          </View>

          {requireEmail ? (
            <View className="gap-1.5">
              <Text className="font-goat-medium text-xs text-foreground">
                {gt("Type your account email ({email})", { email: expectedEmail })}
              </Text>
              <TextInput
                accessibilityLabel={gt("Account email confirmation")}
                autoCapitalize="none"
                autoCorrect={false}
                keyboardType="email-address"
                editable={!busy && !inFlight}
                value={typedEmail}
                onChangeText={setTypedEmail}
                placeholder={expectedEmail}
                className="rounded-xl border border-border bg-subtle px-3 py-2.5 text-sm text-foreground"
              />
            </View>
          ) : null}

          <View className="gap-1.5">
            <Text className="font-goat-medium text-xs text-foreground">
              {gt("Type DELETE ACCOUNT to confirm")}
            </Text>
            <TextInput
              accessibilityLabel={gt("Type DELETE ACCOUNT")}
              autoCapitalize="characters"
              autoCorrect={false}
              editable={!busy && !inFlight}
              value={typedPhrase}
              onChangeText={setTypedPhrase}
              placeholder={DELETE_ACCOUNT_CONFIRM_PHRASE}
              className="rounded-xl border border-border bg-subtle px-3 py-2.5 text-sm text-foreground"
            />
          </View>
        </View>

        {steps.length > 0 ? (
          <View className="gap-1.5 rounded-2xl border border-border bg-card p-4">
            <Text className="font-goat-semibold text-xs text-foreground">
              {gt("Deletion steps")}
            </Text>
            {steps.map((step) => {
              const stepLabel = deletionStepLabel(step.step, gt);
              const statusLabel = deletionStepStatusLabel(step.status, gt);
              return (
                <View key={step.step} className="flex-row items-center justify-between gap-2">
                  <Text className="text-xs text-foreground">{stepLabel}</Text>
                  <Text
                    className={
                      step.status === "failed"
                        ? "font-goat-semibold text-xs text-danger-foreground"
                        : "text-xs text-foreground-muted"
                    }
                  >
                    {step.detail ? `${statusLabel} · ${step.detail}` : statusLabel}
                  </Text>
                </View>
              );
            })}
          </View>
        ) : null}

        {error ? (
          <View className="rounded-2xl border border-danger-border bg-card p-3.5">
            <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
              {error}
            </Text>
          </View>
        ) : null}

        <Pressable
          accessibilityRole="button"
          accessibilityState={{ disabled: !canSubmit }}
          disabled={!canSubmit}
          onPress={() => void handleConfirmDelete()}
          className={
            canSubmit
              ? "min-h-12 flex-row items-center justify-center gap-2 rounded-2xl border border-danger-border bg-danger px-4 py-3.5 active:opacity-85"
              : "min-h-12 flex-row items-center justify-center gap-2 rounded-2xl bg-subtle px-4 py-3.5"
          }
        >
          {busy || inFlight ? <ActivityIndicator /> : null}
          <Text
            className={
              canSubmit
                ? "font-goat-semibold text-base text-danger-foreground"
                : "font-goat-semibold text-base text-foreground-muted"
            }
          >
            {busy
              ? gt("Deleting account…")
              : inFlight
                ? gt("Checking deletion status…")
                : retryMode
                  ? gt("Retry completing deletion")
                  : gt("Permanently delete account")}
          </Text>
        </Pressable>
      </ScrollView>
    </SettingsScreen>
  );
}

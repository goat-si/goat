// Settings › Account (GOAT 2 Mobile): Account profile, Early Access / Relay summary,
// Sign out, Mesh unbind, Pending deletion recovery, and Danger Zone -> Delete Account entry.
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { CommonActions, useFocusEffect, useNavigation } from "@react-navigation/native";
import * as Clipboard from "expo-clipboard";
import { useCallback, useMemo, useRef, useState } from "react";
import { Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironments } from "../../state/environments";
import { isGoat2PenTarget } from "./SettingsRouteScreen.logic";
import { ActiveWebSessionsSection } from "./ActiveWebSessionsSection";
import { MeshDevicesRevokeSection } from "./MeshDevicesRevokeSection";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsSection } from "./components/SettingsSection";
import {
  SettingsEmptySection,
  SettingsErrorNotice,
  SettingsSkeletonSection,
} from "./components/SettingsStates";
import { formatSettingsError } from "./components/settingsErrorCopy";
import {
  cacheMobileAccountStatus,
  fetchMobileAccountStatus,
  logoutMobileAccount,
  maskMobileAccountId,
  runMobileAccountEnvironmentCleanup,
  setMobileAccountDeletedNotice,
  unbindMobileAccount,
  useMobileAccountUiState,
  type MobileAccountStatus,
} from "./goat2AccountClient";

function providerLabel(provider: string, gt: ReturnType<typeof useSafeGT>): string {
  switch (provider.toLowerCase()) {
    case "google":
      return gt("Google");
    case "github":
      return gt("GitHub");
    case "apple":
      return gt("Apple");
    default:
      return gt("Google");
  }
}

function accountWarningStepLabel(step: string, gt: ReturnType<typeof useSafeGT>): string {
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

function accountWarningStatusLabel(status: string, gt: ReturnType<typeof useSafeGT>): string {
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

function tierLabel(tier: string, gt: ReturnType<typeof useSafeGT>): string {
  switch (tier.toLowerCase()) {
    case "ultra":
      return gt("Ultra");
    case "pro":
      return gt("Pro");
    case "free":
      return gt("Free");
    default:
      return gt("Waitlist");
  }
}

export function SettingsAccountRouteScreen() {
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
  const cachedStatus: MobileAccountStatus | null = primaryEnv
    ? (uiState.statusByEnv[primaryEnv.environmentId] ?? null)
    : null;

  const [loading, setLoading] = useState(false);
  const [busyAction, setBusyAction] = useState<"logout" | "unbind" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revealId, setRevealId] = useState(false);
  const [copiedId, setCopiedId] = useState(false);
  const [refreshNonce, setRefreshNonce] = useState(0);
  const statusRead = useRef<{ target: Goat2PenConnectionTarget; connected: boolean } | null>(null);
  const lastTarget = useRef<Goat2PenConnectionTarget | null>(null);
  const environmentId = primaryEnv?.environmentId;
  const connected = primaryEnv?.connection.phase === "connected";
  const loadError = gt("Could not load account status.");

  const loadStatus = useCallback(async () => {
    if (!environmentId || !target) {
      lastTarget.current = null;
      return;
    }
    // Include connection state in the read itself. The release compiler can drop
    // a dependency used only in the callback array, losing the reconnect refresh.
    const read = { target, connected };
    statusRead.current = read;
    setLoading(true);
    setError(null);
    // The sessions section already loads on mount and when its target changes.
    if (lastTarget.current === target) setRefreshNonce((prev) => prev + 1);
    lastTarget.current = target;
    try {
      const next = await fetchMobileAccountStatus(read.target);
      if (read !== statusRead.current) return;
      cacheMobileAccountStatus(environmentId, next);
    } catch (err) {
      if (read !== statusRead.current) return;
      setError(formatSettingsError(err, loadError));
    }
    statusRead.current = null;
    setLoading(false);
  }, [connected, environmentId, loadError, target]);

  useFocusEffect(
    useCallback(() => {
      void loadStatus();
      return () => {
        statusRead.current = null;
      };
    }, [loadStatus]),
  );

  const status = cachedStatus;
  const deletedNotice =
    primaryEnv && uiState.deletedNotice?.environmentId === primaryEnv.environmentId
      ? uiState.deletedNotice
      : null;

  const handleCopyAccountId = (accountId: string) => {
    void Clipboard.setStringAsync(accountId)
      .then(() => {
        setCopiedId(true);
        setTimeout(() => setCopiedId(false), 1800);
      })
      .catch(() => undefined);
  };

  const invalidateStatusRead = () => {
    if (statusRead.current?.target.environmentId === environmentId) {
      statusRead.current = null;
      setLoading(false);
    }
  };

  const handleSignOut = () => {
    if (!primaryEnv || !target || busyAction !== null) return;
    const displayName = status?.account?.displayName || status?.account?.email || gt("this account");
    Dialog.confirm({
      title: gt("Sign out"),
      message: gt(
        "Sign out of {name} on {machine}? Local projects and thread history stay on that computer, while cloud relay and account sync disconnect.",
        { name: displayName, machine: primaryEnv.label },
      ),
      confirmText: gt("Sign out"),
      cancelText: gt("Cancel"),
      destructive: true,
      onConfirm: () => {
        invalidateStatusRead();
        setBusyAction("logout");
        setError(null);
        void logoutMobileAccount(target)
          .then((next) => {
            invalidateStatusRead();
            cacheMobileAccountStatus(primaryEnv.environmentId, next);
          })
          .catch((err: unknown) => {
            setError(formatSettingsError(err, gt("Could not sign out.")));
          })
          .finally(() => setBusyAction(null));
      },
    });
  };

  const handleUnbindMesh = () => {
    if (!primaryEnv || !target || busyAction !== null) return;
    Dialog.confirm({
      title: gt("Unbind mesh from account"),
      message: gt(
        "Detach this mesh from your GOAT Cloud account and sign out {machine}? Local files stay on each computer, but other machines will stop syncing with this account.",
        { machine: primaryEnv.label },
      ),
      confirmText: gt("Unbind mesh"),
      cancelText: gt("Cancel"),
      destructive: true,
      onConfirm: () => {
        invalidateStatusRead();
        setBusyAction("unbind");
        setError(null);
        void unbindMobileAccount(target)
          .then(async (next) => {
            invalidateStatusRead();
            cacheMobileAccountStatus(primaryEnv.environmentId, next);
            if (deletedNotice) {
              setMobileAccountDeletedNotice({ ...deletedNotice, meshStillBound: next.meshBound });
            }
            await runMobileAccountEnvironmentCleanup(primaryEnv.environmentId);
          })
          .catch((err: unknown) => {
            setError(formatSettingsError(err, gt("Could not unbind mesh.")));
          })
          .finally(() => setBusyAction(null));
      },
    });
  };

  const openDeleteScreen = () => {
    navigation.dispatch(CommonActions.navigate("SettingsAccountDelete"));
  };

  const afterDeletionUnbindOnly =
    status !== null &&
    !status.authenticated &&
    !status.deletionPending &&
    status.meshBound &&
    deletedNotice?.meshStillBound === true;

  return (
    <SettingsScreen title={gt("Account")}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-5 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 24 }}
      >
        {!primaryEnv ? (
          <SettingsEmptySection
            icon="desktopcomputer"
            title={gt("No paired machine connected")}
            detail={gt(
              "Pair a GOAT 2 computer first to view your account, manage mesh binding, or delete your account.",
            )}
            actionLabel={gt("Pair a machine")}
            onAction={() => navigation.dispatch(CommonActions.navigate("SettingsEnvironments"))}
          />
        ) : (
          <>
            {loading && !status ? (
              <SettingsSkeletonSection
                title={gt("Account")}
                rows={3}
                label={gt("Checking account status…")}
              />
            ) : null}

            {error ? (
              <SettingsErrorNotice
                message={error}
                retryLabel={gt("Retry")}
                disabled={loading}
                onRetry={() => void loadStatus()}
              />
            ) : null}

            {/* Pending Deletion Recovery Card */}
            {status?.deletionPending ? (
              <View className="gap-3 rounded-2xl border border-danger-border bg-card p-4">
                <View className="flex-row items-center gap-2">
                  <SymbolView
                    name="exclamationmark.triangle"
                    size={18}
                    tintColorClassName="accent-danger-foreground"
                  />
                  <Text className="font-goat-semibold text-base text-danger-foreground">
                    {gt("Account deletion pending")}
                  </Text>
                </View>
                <Text className="text-sm text-foreground-muted">
                  {gt(
                    "A previous account deletion did not finish remotely. Your local state was preserved so you can retry safely.",
                  )}
                </Text>
                {status.pendingDeletionEmail || status.pendingDeletionAccountId ? (
                  <View className="gap-1 border-t border-border-subtle pt-3">
                    {status.pendingDeletionEmail ? (
                      <Text className="font-goat-medium text-sm text-foreground">
                        {status.pendingDeletionEmail}
                      </Text>
                    ) : null}
                    {status.pendingDeletionAccountId ? (
                      <Text className="text-xs text-foreground-muted">
                        {maskMobileAccountId(status.pendingDeletionAccountId)}
                      </Text>
                    ) : null}
                  </View>
                ) : null}
                <Pressable
                  accessibilityRole="button"
                  onPress={openDeleteScreen}
                  className="min-h-11 items-center justify-center rounded-xl border border-danger-border bg-danger px-4 py-3 active:opacity-85"
                >
                  <Text className="font-goat-semibold text-sm text-danger-foreground">
                    {gt("Retry completing deletion")}
                  </Text>
                </Pressable>
              </View>
            ) : null}

            {/* Post-deletion confirmation banner */}
            {deletedNotice && !status?.authenticated && !status?.deletionPending ? (
              <View className="gap-2 rounded-2xl border border-border bg-card p-4">
                <Text className="font-goat-semibold text-base text-foreground">
                  {gt("Account deleted")}
                </Text>
                <Text className="text-sm text-foreground-muted">
                  {gt(
                    "Your GOAT Cloud account has been permanently deleted. Local projects and threads on your computer were kept.",
                  )}
                </Text>
                {deletedNotice.partialWarnings.length > 0 ? (
                  <View className="gap-1 pt-1">
                    {deletedNotice.partialWarnings.map((warn) => (
                      <Text key={warn.step} className="text-xs text-danger-foreground">
                        {accountWarningStepLabel(warn.step, gt)}:{" "}
                        {warn.detail ?? accountWarningStatusLabel(warn.status, gt)}
                      </Text>
                    ))}
                  </View>
                ) : null}
              </View>
            ) : null}

            {/* Signed-in Profile & Identity */}
            {status?.authenticated && status.account ? (
              <>
                <View className="gap-3 rounded-2xl border border-border bg-card p-4">
                  <View className="flex-row items-center gap-3">
                    <View className="size-11 items-center justify-center rounded-full bg-primary">
                      <Text className="font-goat-semibold text-base text-primary-foreground">
                        {(status.account.displayName.trim().charAt(0) || "G").toUpperCase()}
                      </Text>
                    </View>
                    <View className="min-w-0 flex-1">
                      <Text numberOfLines={1} className="font-goat-semibold text-base text-foreground">
                        {status.account.displayName}
                      </Text>
                      {status.account.email ? (
                        <Text numberOfLines={1} className="text-sm text-foreground-muted">
                          {status.account.email}
                        </Text>
                      ) : null}
                    </View>
                  </View>

                  <View className="gap-2 border-t border-border pt-3">
                    <View className="flex-row items-center justify-between gap-2">
                      <Text className="text-xs text-foreground-muted">{gt("Account ID")}</Text>
                      <View className="flex-row items-center gap-2">
                        <Text className="text-xs text-foreground">
                          {revealId ? status.account.accountId : maskMobileAccountId(status.account.accountId)}
                        </Text>
                        <Pressable
                          accessibilityRole="button"
                          accessibilityLabel={revealId ? gt("Hide account ID") : gt("Show account ID")}
                          onPress={() => setRevealId((prev) => !prev)}
                          hitSlop={12}
                          className="min-h-11 min-w-11 items-center justify-center"
                        >
                          <SymbolView name={revealId ? "eye.slash" : "eye"} size={16} tintColorClassName="accent-icon-muted" />
                        </Pressable>
                        <Pressable
                          accessibilityRole="button"
                          accessibilityLabel={gt("Copy account ID")}
                          onPress={() => handleCopyAccountId(status.account?.accountId ?? "")}
                          hitSlop={12}
                          className="min-h-11 min-w-11 items-center justify-center"
                        >
                          <SymbolView
                            name={copiedId ? "checkmark" : "doc.on.doc"}
                            size={16}
                            tintColorClassName="accent-icon-muted"
                          />
                        </Pressable>
                      </View>
                    </View>

                    <View className="flex-row items-center justify-between gap-2">
                      <Text className="text-xs text-foreground-muted">{gt("Provider")}</Text>
                      <Text className="font-goat-medium text-xs text-foreground">
                        {providerLabel(status.account.provider, gt)}
                      </Text>
                    </View>

                    {status.earlyAccess ? (
                      <View className="flex-row items-center justify-between gap-2">
                        <Text className="text-xs text-foreground-muted">{gt("Early access & relay")}</Text>
                        <Text className="font-goat-medium text-xs text-foreground">
                          {tierLabel(status.earlyAccess.tier, gt)}
                        </Text>
                      </View>
                    ) : null}

                    <View className="flex-row items-center justify-between gap-2">
                      <Text className="text-xs text-foreground-muted">{gt("Mesh binding")}</Text>
                      <Text className="font-goat-medium text-xs text-foreground">
                        {status.meshBound ? gt("Bound to account") : gt("Not bound")}
                      </Text>
                    </View>

                    <View className="flex-row items-center justify-between gap-2">
                      <Text className="text-xs text-foreground-muted">{gt("Paired machine")}</Text>
                      <Text className="font-goat-medium text-xs text-foreground">{primaryEnv.label}</Text>
                    </View>
                  </View>
                </View>

                <SettingsSection title={gt("Session")}>
                  <SettingsRow
                    icon="rectangle.portrait.and.arrow.right"
                    label={busyAction === "logout" ? gt("Signing out…") : gt("Sign out")}
                    value={gt("Signs out this machine only; local projects and threads stay.")}
                    valuePosition="below"
                    disabled={busyAction !== null}
                    onPress={handleSignOut}
                  />
                  <SettingsRow
                    icon="arrow.clockwise"
                    label={gt("Refresh status")}
                    disabled={loading || busyAction !== null}
                    onPress={() => void loadStatus()}
                  />
                </SettingsSection>

                {target ? (
                  <>
                    <ActiveWebSessionsSection
                      key={JSON.stringify([primaryEnv.environmentId, status.account.accountId])}
                      environmentId={primaryEnv.environmentId}
                      target={target}
                      refreshNonce={refreshNonce}
                    />
                    <MeshDevicesRevokeSection
                      environmentId={primaryEnv.environmentId}
                      target={target}
                    />
                  </>
                ) : null}
              </>
            ) : status && !status.deletionPending ? (
              <View className="gap-2 rounded-2xl border border-border bg-card p-4">
                <Text className="font-goat-semibold text-base text-foreground">{gt("Not signed in")}</Text>
                <Text className="text-sm text-foreground-muted">
                  {gt("Sign in on your GOAT desktop app to connect your cloud account and relay.")}
                </Text>
                {status.deletionHold ? (
                  <Text className="text-xs text-foreground-muted">
                    {gt("Cloud relay remains disconnected on this machine until you sign in again.")}
                  </Text>
                ) : null}
              </View>
            ) : null}

            {/* Danger Zone: Unbind mesh & Delete Account */}
            {status && !status.deletionPending && (status.authenticated || status.meshBound) ? (
              <SettingsSection title={gt("Danger zone")}>
                {status.meshBound ? (
                  <SettingsRow
                    icon="link"
                    label={
                      busyAction === "unbind"
                        ? gt("Unbinding mesh…")
                        : afterDeletionUnbindOnly
                          ? gt("Finish unbinding mesh")
                          : gt("Unbind mesh from account")
                    }
                    value={
                      afterDeletionUnbindOnly
                        ? gt("Your cloud account is deleted. Finish clearing the remaining mesh binding on this computer.")
                        : gt("Detaches your mesh from this cloud account and signs out this machine.")
                    }
                    valuePosition="below"
                    disabled={busyAction !== null}
                    onPress={handleUnbindMesh}
                  />
                ) : null}
                {!afterDeletionUnbindOnly ? (
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={gt("Delete account")}
                    disabled={busyAction !== null}
                    onPress={openDeleteScreen}
                    className="flex-row items-center gap-3 px-4 py-3.5 active:opacity-80"
                  >
                    <SymbolView name="trash" size={20} tintColorClassName="accent-danger-foreground" />
                    <View className="min-w-0 flex-1 gap-0.5">
                      <Text className="font-goat-semibold text-base text-danger-foreground">
                        {gt("Delete account")}
                      </Text>
                      <Text className="text-xs text-foreground-muted">
                        {gt("Permanently delete your GOAT Cloud account, relay access, and bindings.")}
                      </Text>
                    </View>
                    <SymbolView name="chevron.right" size={13} tintColorClassName="accent-icon-muted" />
                  </Pressable>
                ) : null}
              </SettingsSection>
            ) : null}
          </>
        )}
      </ScrollView>
    </SettingsScreen>
  );
}

// "Your machines" auto-discovery section for Pair, Environments, and Account screens (Slice 2).
// Follows GOAT 2 Recessed Precision / Layered Neutral design system: monochrome surfaces,
// AppSymbol icons, semantic Uniwind tokens only (zero raw hex, zero <12px text), React Compiler safe.
import { useEffect } from "react";
import { ActivityIndicator, Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT } from "../../i18n/safeGT";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import {
  useMobileAccountDiscovery,
  type DiscoveredAccountMachine,
  type MobileAccountDiscoveryController,
} from "./mobileAccountDiscovery";
import { getMobileAccountDiscoveryController } from "./mobileAccountDiscoveryInstance";

function formatSasCodeDisplay(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) {
    return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  }
  return code;
}

export interface MobileAccountDiscoverySectionProps {
  /** Injectable controller for deterministic unit tests and isolated preview fixtures. */
  readonly controller?: MobileAccountDiscoveryController;
  /** Called after the user taps Connect and an admission finishes (optional navigation hook). */
  readonly onMachinePaired?: () => void;
}

export function MobileAccountDiscoverySection({
  controller: injectedController,
}: MobileAccountDiscoverySectionProps) {
  const gt = useSafeGT();
  const theme = useUniwindTheme();
  const controller = injectedController ?? getMobileAccountDiscoveryController();
  const snapshot = useMobileAccountDiscovery(controller);

  useEffect(() => {
    if (snapshot.phase === "idle") {
      void controller.hydrate();
    }
  }, [controller, snapshot.phase]);

  const handleSignOutPress = () => {
    const label = snapshot.session?.email || snapshot.session?.displayName || gt("your account");
    Dialog.confirm({
      title: gt("Sign out"),
      message: gt(
        "Sign out of {account} on this phone? Account-linked connections and automatic discovery will disconnect; QR-paired computers stay connected.",
        { account: label },
      ),
      confirmText: gt("Sign out"),
      cancelText: gt("Cancel"),
      destructive: true,
      onConfirm: () => {
        void controller.signOut();
      },
    });
  };

  if (snapshot.phase === "hydrating") {
    return (
      <View
        testID="mobile-account-discovery-loading"
        className="flex-row items-center gap-3 rounded-2xl border border-border bg-card p-4"
      >
        <ActivityIndicator size="small" color={theme["--color-foreground-muted"]} />
        <Text className="text-sm text-foreground-muted">
          {gt("Checking your GOAT account…")}
        </Text>
      </View>
    );
  }

  if (snapshot.phase === "channel_mismatch") {
    return (
      <View
        testID="mobile-account-discovery-channel-mismatch"
        className="gap-2 rounded-2xl border border-border bg-card p-4"
      >
        <View className="flex-row items-center gap-2">
          <SymbolView
            name="exclamationmark.triangle"
            size={16}
            tintColorClassName="accent-danger-foreground"
            type="monochrome"
          />
          <Text className="font-goat-semibold text-sm text-danger-foreground">
            {gt("Channel mismatch")}
          </Text>
        </View>
        <Text className="text-xs leading-relaxed text-foreground-muted">
          {gt("This app build does not match its native Pen channel. Automatic discovery is disabled for safety.")}
        </Text>
      </View>
    );
  }

  const isSignedIn = snapshot.phase === "signed_in" && snapshot.session !== null;

  return (
    <View testID="mobile-account-discovery-section" className="gap-3">
      <View className="flex-row items-center justify-between px-1">
        <View className="flex-row items-center gap-2">
          <SymbolView
            name="lock.shield"
            size={15}
            tintColorClassName="accent-foreground-muted"
            type="monochrome"
          />
          <Text className="font-goat-semibold text-xs uppercase tracking-wider text-foreground-muted">
            {gt("Your machines")}
          </Text>
        </View>
        {isSignedIn ? (
          <Pressable
            testID="mobile-account-sign-out-button"
            onPress={handleSignOutPress}
            disabled={snapshot.busy}
            hitSlop={8}
            accessibilityRole="button"
            accessibilityLabel={gt("Sign out")}
            className="active:opacity-70"
          >
            <Text className="font-goat-medium text-xs text-foreground-muted">
              {gt("Sign out")}
            </Text>
          </Pressable>
        ) : null}
      </View>

      {snapshot.phase === "sign_out_failed" ? (
        <View
          testID="mobile-account-sign-out-failed"
          className="gap-3 rounded-2xl border border-border bg-card p-4"
        >
          <View className="flex-row items-center gap-2">
            <SymbolView
              name="exclamationmark.triangle"
              size={16}
              tintColorClassName="accent-danger-foreground"
              type="monochrome"
            />
            <Text className="font-goat-semibold text-sm text-danger-foreground">
              {gt("Sign-out incomplete")}
            </Text>
          </View>
          <Text className="text-xs leading-relaxed text-foreground-muted">
            {gt("Could not clear secure credentials on this device. Retry sign-out to lock this account.")}
          </Text>
          <Pressable
            testID="mobile-account-retry-sign-out"
            onPress={() => void controller.signOut()}
            disabled={snapshot.busy}
            accessibilityRole="button"
            className="items-center justify-center rounded-xl border border-border bg-subtle px-4 py-2.5 active:opacity-80"
          >
            <Text className="font-goat-semibold text-sm text-foreground">
              {gt("Retry sign-out")}
            </Text>
          </Pressable>
        </View>
      ) : !isSignedIn ? (
        <View
          testID="mobile-account-signed-out-card"
          className="gap-3.5 rounded-2xl border border-border bg-card p-4"
        >
          <View className="gap-1">
            <Text className="font-goat-semibold text-base text-foreground">
              {gt("Find your GOAT 2 computers")}
            </Text>
            <Text className="text-sm leading-normal text-foreground-muted">
              {gt("Sign in with your GOAT account to discover your computers over end-to-end encrypted Pen 2 and connect with one tap.")}
            </Text>
          </View>

          {snapshot.errorMessage ? (
            <View className="flex-row items-start gap-2 rounded-xl border border-border bg-subtle p-3">
              <SymbolView
                name="exclamationmark.triangle"
                size={15}
                tintColorClassName="accent-danger-foreground"
                type="monochrome"
              />
              <Text
                testID="mobile-account-error-banner"
                className="flex-1 text-xs leading-relaxed text-danger-foreground"
              >
                {snapshot.errorMessage}
              </Text>
            </View>
          ) : null}

          <View className="gap-2">
            <Pressable
              testID="mobile-oauth-google-button"
              onPress={() => void controller.signIn("google")}
              disabled={snapshot.busy}
              accessibilityRole="button"
              className="min-h-11 flex-row items-center justify-center gap-2 rounded-full bg-foreground px-4 py-2.5 active:opacity-80"
            >
              {snapshot.phase === "signing_in" ? (
                <ActivityIndicator size="small" color={theme["--color-screen"]} />
              ) : (
                <SymbolView
                  name="person.crop.circle"
                  size={17}
                  tintColorClassName="accent-screen"
                  type="monochrome"
                />
              )}
              <Text className="font-goat-semibold text-sm text-screen">
                {snapshot.phase === "signing_in"
                  ? gt("Signing in…")
                  : gt("Continue with Google")}
              </Text>
            </Pressable>

            <Pressable
              testID="mobile-oauth-github-button"
              onPress={() => void controller.signIn("github")}
              disabled={snapshot.busy}
              accessibilityRole="button"
              className="min-h-11 flex-row items-center justify-center gap-2 rounded-full bg-subtle-strong px-4 py-2.5 active:opacity-80"
            >
              <SymbolView
                name="safari"
                size={15}
                tintColorClassName="accent-foreground"
                type="monochrome"
              />
              <Text className="font-goat-medium text-sm text-foreground">
                {gt("Continue with GitHub")}
              </Text>
            </Pressable>
          </View>

          <Text className="text-xs leading-relaxed text-foreground-muted">
            {gt("Every new connection still requires 1-click confirmation with a matching 6-digit code on your computer. QR pairing below always works without an account.")}
          </Text>
        </View>
      ) : (
        <View
          testID="mobile-account-signed-in-card"
          className="gap-3 rounded-2xl border border-border bg-card p-4"
        >
          <View className="flex-row items-center justify-between gap-2">
            <View className="flex-1 gap-0.5">
              <Text className="font-goat-semibold text-sm text-foreground" numberOfLines={1}>
                {snapshot.session.displayName}
              </Text>
              {snapshot.session.email ? (
                <Text className="text-xs text-foreground-muted" numberOfLines={1}>
                  {snapshot.session.email}
                </Text>
              ) : null}
            </View>
            <View className="flex-row items-center gap-1.5 rounded-full border border-border bg-subtle px-2.5 py-1">
              <SymbolView
                name="lock.shield"
                size={12}
                tintColorClassName="accent-foreground-muted"
                type="monochrome"
              />
              <Text className="font-goat-medium text-xs text-foreground-muted">
                {snapshot.roomStatus === "subscribed"
                  ? gt("Live E2EE")
                  : snapshot.roomStatus === "connecting" || snapshot.roomStatus === "reconnecting"
                    ? gt("Syncing…")
                    : snapshot.rosterUnverified
                      ? gt("Verify SAS")
                      : gt("Account roster")}
              </Text>
            </View>
          </View>

          {snapshot.mismatch.hasDifferentAccount ? (
            <View
              testID="mobile-account-mismatch-banner"
              className="flex-row items-start gap-2.5 rounded-xl border border-border bg-subtle p-3"
            >
              <SymbolView
                name="exclamationmark.triangle"
                size={15}
                tintColorClassName="accent-foreground"
                type="monochrome"
              />
              <View className="flex-1 gap-0.5">
                <Text className="font-goat-semibold text-xs text-foreground">
                  {gt("Existing paired machines kept")}
                </Text>
                <Text className="text-xs leading-relaxed text-foreground-muted">
                  {gt(
                    "You have {count} computer paired with another account. Existing connections are kept intact and never cross-linked.",
                    { count: String(snapshot.mismatch.differentAccountCount) },
                  )}
                </Text>
              </View>
            </View>
          ) : null}

          {snapshot.pendingAdmission ? (
            <View
              testID="mobile-account-pending-admission"
              className="gap-3 rounded-xl border border-border bg-subtle p-3.5"
            >
              <View className="flex-row items-center justify-between gap-2">
                <View className="flex-row items-center gap-2">
                  <ActivityIndicator size="small" color={theme["--color-foreground"]} />
                  <Text className="font-goat-semibold text-sm text-foreground">
                    {snapshot.pendingAdmission.stage === "waiting_approval"
                      ? gt("Approve on {machine}", { machine: snapshot.pendingAdmission.machineName })
                      : gt("Reaching {machine}…", { machine: snapshot.pendingAdmission.machineName })}
                  </Text>
                </View>
                <Pressable
                  testID="mobile-account-cancel-admission"
                  onPress={() => void controller.cancelPendingAdmission()}
                  hitSlop={8}
                  accessibilityRole="button"
                  className="active:opacity-70"
                >
                  <Text className="font-goat-medium text-xs text-foreground-muted">
                    {gt("Cancel")}
                  </Text>
                </Pressable>
              </View>

              {snapshot.pendingAdmission.sasCode ? (
                <View className="items-center gap-1 rounded-xl border border-border bg-card px-4 py-3">
                  <Text className="text-xs text-foreground-muted">
                    {gt("Verification code")}
                  </Text>
                  <Text
                    testID="mobile-account-sas-code"
                    className="font-goat-mono font-goat-semibold text-2xl tracking-widest text-foreground"
                  >
                    {formatSasCodeDisplay(snapshot.pendingAdmission.sasCode)}
                  </Text>
                  <Text className="text-center text-xs leading-relaxed text-foreground-muted">
                    {gt("Confirm this code matches on your desktop and click Allow.")}
                  </Text>
                </View>
              ) : null}
            </View>
          ) : null}

          {snapshot.errorMessage ? (
            <View className="flex-row items-start gap-2 rounded-xl border border-border bg-subtle p-3">
              <SymbolView
                name="exclamationmark.triangle"
                size={15}
                tintColorClassName="accent-danger-foreground"
                type="monochrome"
              />
              <Text
                testID="mobile-account-error-banner"
                className="flex-1 text-xs leading-relaxed text-danger-foreground"
              >
                {snapshot.errorMessage}
              </Text>
            </View>
          ) : null}

          {snapshot.machines.length === 0 ? (
            <View
              testID="mobile-account-empty-roster"
              className="gap-1 rounded-xl border border-border bg-subtle p-3.5"
            >
              <Text className="font-goat-medium text-sm text-foreground">
                {gt("No computers found on this account yet")}
              </Text>
              <Text className="text-xs leading-relaxed text-foreground-muted">
                {gt("Sign into the same GOAT account on GOAT Desktop, or scan a QR code below to pair right away.")}
              </Text>
            </View>
          ) : (
            <View className="gap-2">
              {snapshot.machines.map((machine: DiscoveredAccountMachine) => {
                const isConnectingThis = snapshot.pendingAdmission?.nodeId === machine.nodeId;
                const connectDisabled =
                  machine.alreadyPaired || snapshot.pendingAdmission !== null || snapshot.busy;
                return (
                  <View
                    key={machine.nodeId}
                    testID={`mobile-discovered-machine-${machine.nodeId}`}
                    className="flex-row items-center justify-between gap-3 rounded-xl border border-border bg-subtle px-3.5 py-3"
                  >
                    <View className="flex-1 flex-row items-center gap-3">
                      <View className="h-9 w-9 items-center justify-center rounded-xl border border-border bg-card">
                        <SymbolView
                          name="desktopcomputer"
                          size={18}
                          tintColorClassName="accent-foreground"
                          type="monochrome"
                        />
                      </View>
                      <View className="flex-1 gap-0.5">
                        <Text className="font-goat-semibold text-sm text-foreground" numberOfLines={1}>
                          {machine.name}
                        </Text>
                        <Text className="text-xs text-foreground-muted" numberOfLines={1}>
                          {machine.alreadyPaired
                            ? gt("Paired on this phone")
                            : machine.online
                              ? gt("Online · Encrypted Pen 2")
                              : snapshot.rosterUnverified
                                ? gt("Unverified hint · Confirm 6-digit code")
                                : gt("Ready to request approval")}
                        </Text>
                      </View>
                    </View>

                    {machine.alreadyPaired ? (
                      <Pressable
                        testID={`mobile-discovered-open-${machine.nodeId}`}
                        onPress={() => void controller.openPairedMachine(machine.nodeId)}
                        disabled={snapshot.busy}
                        accessibilityRole="button"
                        className="flex-row items-center gap-1 rounded-full border border-border bg-card px-3 py-1.5 active:opacity-80"
                      >
                        <SymbolView
                          name="checkmark"
                          size={13}
                          tintColorClassName="accent-foreground"
                          type="monochrome"
                        />
                        <Text className="font-goat-semibold text-xs text-foreground">
                          {gt("Open")}
                        </Text>
                      </Pressable>
                    ) : (
                      <Pressable
                        testID={`mobile-discovered-connect-${machine.nodeId}`}
                        onPress={() => void controller.connectMachine(machine.nodeId)}
                        disabled={connectDisabled}
                        accessibilityRole="button"
                        className="rounded-full bg-foreground px-3.5 py-1.5 active:opacity-80"
                      >
                        <Text className="font-goat-semibold text-xs text-screen">
                          {isConnectingThis ? gt("Waiting…") : gt("Connect")}
                        </Text>
                      </Pressable>
                    )}
                  </View>
                );
              })}
            </View>
          )}
        </View>
      )}
    </View>
  );
}

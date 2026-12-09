/**
 * Recessed Precision mobile sign-in & automatic Pen 2 machine discovery card.
 * Uses the system authentication browser ONLY (ASWebAuthenticationSession / Custom Tabs)
 * with PKCE S256 + CSPRNG state, Keychain/Keystore storage, and 6-digit SAS Desktop approval (T6).
 */
import * as Haptics from "expo-haptics";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { ActivityIndicator, Platform, Pressable, View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { MOBILE_APP_IDENTITY, PRODUCTION_SCHEME } from "@goat/shared/mobileAppIdentity";
import {
  buildDirectPkceOAuthUrl,
  buildMobileOAuthRedirectUri,
  createMobilePkceSession,
  openSystemAuthBrowser,
  parseMobileOAuthCallback,
  pollSignedMobileDeviceTokenOnce,
  sanitizeMobileAuthError,
  startSignedMobileDeviceLogin,
  type MobileDeviceLoginStart,
} from "../cloud/mobileOAuth";
import {
  mobileCloudSession,
  type MobileCloudMachineEntry,
} from "../cloud/mobileCloudSession";

function activeAppScheme(): string {
  const variant = process.env.APP_VARIANT;
  if (variant === "development") return MOBILE_APP_IDENTITY.development.scheme;
  if (variant === "preview") return MOBILE_APP_IDENTITY.preview.scheme;
  return PRODUCTION_SCHEME;
}

function formatSasCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  return digits.length === 6 ? `${digits.slice(0, 3)} ${digits.slice(3)}` : code;
}

export function MobileAccountSignInCard(props: { readonly disabled?: boolean }) {
  const gt = useSafeGT();
  const snap = useSyncExternalStore(
    mobileCloudSession.subscribe,
    mobileCloudSession.getSnapshot,
    mobileCloudSession.getSnapshot,
  );
  const [activeDeviceLogin, setActiveDeviceLogin] = useState<MobileDeviceLoginStart | null>(null);
  const [activeAuthUrl, setActiveAuthUrl] = useState<string | null>(null);
  const [busyMachineId, setBusyMachineId] = useState<string | null>(null);
  const [cachedAssertionJson, setCachedAssertionJson] = useState<string | null>(null);
  const pollTimerRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const approvalPollRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const cancelledRef = useRef(false);

  useEffect(() => {
    void mobileCloudSession.restore().catch(() => undefined);
    return () => {
      cancelledRef.current = true;
      if (pollTimerRef.current) {
        clearInterval(pollTimerRef.current);
        pollTimerRef.current = null;
      }
      if (approvalPollRef.current) {
        clearInterval(approvalPollRef.current);
        approvalPollRef.current = null;
      }
    };
  }, []);

  // Poll listed-client Noise_IK `GET /api/account/room-key` while awaiting Desktop 1-click approval (P1 #3).
  useEffect(() => {
    if (approvalPollRef.current) {
      clearInterval(approvalPollRef.current);
      approvalPollRef.current = null;
    }
    const pending = snap.pendingApproval;
    const machine = pending
      ? snap.account?.machines.find((m) => m.nodeId === pending.nodeId) ?? null
      : null;
    if (snap.status !== "awaiting_approval" || !pending || !machine) return;

    let stopped = false;
    const checkApprovedOnce = async () => {
      if (stopped) return;
      try {
        const connected = await mobileCloudSession.completeApprovedMachineConnection({
          machine,
          fetchRoomKeyOverPen: async (opts) => {
            const [penNative, fs] = await Promise.all([
              import("@goat/mobile-pen-native"),
              import("expo-file-system"),
            ]);
            const sinkPath = `${fs.Paths.cache.uri.replace(/^file:\/\//, "")}/pen-room-key-${Date.now()}.json`;
            try {
              const res = await penNative.fetchToSink({
                noiseKey: opts.noiseKey,
                requestId: `rk-${Date.now()}`,
                nodeId: opts.nodeId,
                noisePub: opts.noisePub,
                relays: [...opts.relays],
                service: "goat2",
                timeoutMs: 4000,
                method: "GET",
                path: "/api/account/room-key",
                sinkPath,
              });
              if (res.status !== 200) return null;
              const file = new fs.File(fs.Paths.cache, sinkPath.split("/").pop()!);
              try {
                const parsed = JSON.parse(await file.text()) as {
                  roomKey?: string;
                  relayUrl?: string;
                };
                if (!parsed.roomKey) return null;
                return {
                  roomKey: parsed.roomKey,
                  ...(parsed.relayUrl ? { relayUrl: parsed.relayUrl } : {}),
                };
              } finally {
                try {
                  file.delete();
                } catch {
                  // Best-effort scratch file cleanup so roomKey never lingers in cache dir.
                }
              }
            } catch {
              return null;
            }
          },
          onConnected: async (approvedMachine) => {
            const { getMobilePenMachines } = await import("../../connection/penPairingPlatform");
            const machines = await getMobilePenMachines();
            await machines.completeMachineIdentity(approvedMachine.nodeId, {
              environmentId: approvedMachine.nodeId,
              label: approvedMachine.name,
            }).catch(() => undefined);
            void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
          },
        });
        if (connected && approvalPollRef.current) {
          clearInterval(approvalPollRef.current);
          approvalPollRef.current = null;
        }
      } catch {
        // Still waiting for Desktop approval (4401 until listed).
      }
    };
    void checkApprovedOnce();
    approvalPollRef.current = setInterval(() => {
      void checkApprovedOnce();
    }, 2500);
    return () => {
      stopped = true;
      if (approvalPollRef.current) {
        clearInterval(approvalPollRef.current);
        approvalPollRef.current = null;
      }
    };
  }, [snap.status, snap.pendingApproval, snap.account]);

  const stopPolling = () => {
    if (pollTimerRef.current) {
      clearInterval(pollTimerRef.current);
      pollTimerRef.current = null;
    }
    setActiveDeviceLogin(null);
    setActiveAuthUrl(null);
  };

  const handleCancelSignIn = () => {
    cancelledRef.current = true;
    stopPolling();
    mobileCloudSession.setError("");
  };

  const handleGoogleSignIn = async () => {
    if (props.disabled) return;
    cancelledRef.current = false;
    stopPolling();
    mobileCloudSession.setSigningIn();
    try {
      const Device = await import("expo-device").catch(() => null);
      const deviceName = Device?.deviceName ?? (Platform.OS === "ios" ? "iPhone" : "Android");
      const [{ noiseKey }, pkce] = await Promise.all([
        mobileCloudSession.ensurePhoneIdentity(),
        createMobilePkceSession(),
      ]);
      const started = await startSignedMobileDeviceLogin({
        noiseKey,
        provider: "google",
        deviceName,
      });
      if (cancelledRef.current) return;
      setActiveDeviceLogin(started);
      const redirectUri = buildMobileOAuthRedirectUri(activeAppScheme());
      const authUrl = buildDirectPkceOAuthUrl({
        provider: "google",
        redirectUri,
        pkce,
        userCode: started.userCode,
      });
      setActiveAuthUrl(authUrl);

      const pollOnce = async () => {
        if (cancelledRef.current || Date.now() >= started.expiresAtMs) {
          stopPolling();
          if (!cancelledRef.current) {
            mobileCloudSession.setError(gt("Sign-in timed out. Try again."));
          }
          return;
        }
        try {
          const payload = await pollSignedMobileDeviceTokenOnce({
            noiseKey,
            deviceCode: started.deviceCode,
          });
          if (!payload || cancelledRef.current) return;
          stopPolling();
          setCachedAssertionJson(payload.assertionJson);
          await mobileCloudSession.applySignedInPayload({
            accountId: payload.accountId,
            email: payload.email,
            provider: payload.provider,
            meshId: payload.meshId,
            members: payload.members,
            entitlement: payload.entitlement,
          });
          void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
        } catch (err: unknown) {
          if (cancelledRef.current) return;
          stopPolling();
          mobileCloudSession.setError(sanitizeMobileAuthError(err));
        }
      };

      // Start polling canonical signed `/v1/device/token` while the system browser session runs.
      const intervalMs = Math.max(2000, started.intervalSec * 1000);
      pollTimerRef.current = setInterval(() => {
        void pollOnce();
      }, intervalMs);

      const browserResult = await openSystemAuthBrowser(authUrl, redirectUri);
      if (cancelledRef.current) return;
      if (browserResult.type === "success" && "url" in browserResult && typeof browserResult.url === "string") {
        const verified = parseMobileOAuthCallback(browserResult.url, redirectUri, pkce.state);
        if (!verified.ok) {
          stopPolling();
          mobileCloudSession.setError(verified.error);
          return;
        }
        // Callback passed allowlist + constant-time PKCE state verification -> trigger immediate poll.
        await pollOnce();
      }
    } catch (err: unknown) {
      stopPolling();
      mobileCloudSession.setError(sanitizeMobileAuthError(err));
    }
  };

  const handleRequestMachineApproval = async (machine: MobileCloudMachineEntry) => {
    if (!cachedAssertionJson) {
      mobileCloudSession.setError(gt("Sign in again to refresh device authorization."));
      return;
    }
    setBusyMachineId(machine.nodeId);
    try {
      const Device = await import("expo-device").catch(() => null);
      await mobileCloudSession.requestDesktopApproval({
        machine,
        assertionJson: cachedAssertionJson,
        deviceName: Device?.deviceName ?? (Platform.OS === "ios" ? "iPhone" : "Android"),
        platform: Platform.OS === "ios" ? "ios" : Platform.OS === "android" ? "android" : "mobile",
        requestId: `acct-${Date.now()}-${machine.nodeId.slice(0, 8)}`,
      });
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
    } catch (err: unknown) {
      mobileCloudSession.setError(sanitizeMobileAuthError(err));
    } finally {
      setBusyMachineId(null);
    }
  };

  const handleSignOut = async () => {
    stopPolling();
    setCachedAssertionJson(null);
    await mobileCloudSession.signOut();
  };

  const roomPillLabel =
    snap.roomState === "connected"
      ? gt("Live")
      : snap.roomState === "connecting"
        ? gt("Connecting")
        : snap.roomState === "paused"
          ? gt("Paused")
          : gt("Pen 2 E2EE");

  return (
    <View
      testID="mobile-account-signin-card"
      collapsable={false}
      className="gap-3.5 rounded-[26px] border border-border bg-grouped-card p-4 border-continuous"
    >
      <View className="flex-row items-center justify-between gap-2">
        <View className="flex-row items-center gap-2.5 flex-1">
          <View className="h-8 w-8 items-center justify-center rounded-full border border-border bg-card">
            <SymbolView
              name="person.crop.circle"
              size={18}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
          </View>
          <View className="flex-1">
            <Text className="font-goat-semibold text-base text-foreground">
              {snap.account ? gt("GOAT Account") : gt("Connect with Google")}
            </Text>
            <Text className="text-xs text-foreground-muted" numberOfLines={1}>
              {snap.account
                ? snap.account.email || snap.account.accountId
                : gt("Find your signed-in machines automatically")}
            </Text>
          </View>
        </View>
        <View className="rounded-full border border-border bg-card px-2.5 py-1">
          <Text className="font-goat-medium text-[11px] text-foreground-secondary">
            {roomPillLabel}
          </Text>
        </View>
      </View>

      {snap.status === "awaiting_approval" && snap.pendingApproval ? (
        <View
          testID="mobile-account-pending-approval"
          className="gap-2 rounded-2xl border border-border bg-card p-3.5 border-continuous"
        >
          <Text className="font-goat-medium text-sm text-foreground">
            {gt("Approve on {machine}", { machine: snap.pendingApproval.machineName })}
          </Text>
          <Text className="text-xs leading-relaxed text-foreground-muted">
            {gt("Match this 6-digit code on your computer and click Approve.")}
          </Text>
          <Text
            testID="mobile-account-sas-code"
            className="text-center font-goat-semibold text-2xl tracking-[0.22em] text-foreground py-1"
          >
            {formatSasCode(snap.pendingApproval.code)}
          </Text>
        </View>
      ) : activeDeviceLogin ? (
        <View
          testID="mobile-account-device-code"
          className="gap-2.5 rounded-2xl border border-border bg-card p-3.5 border-continuous"
        >
          <View className="flex-row items-center justify-between">
            <Text className="font-goat-medium text-sm text-foreground">
              {gt("Finish sign-in in your browser")}
            </Text>
            <ActivityIndicator size="small" />
          </View>
          <Text className="text-center font-goat-semibold text-xl tracking-[0.18em] text-foreground py-1">
            {activeDeviceLogin.userCode}
          </Text>
          <View className="flex-row gap-2">
            <Pressable
              accessibilityRole="button"
              onPress={() => {
                void openSystemAuthBrowser(
                  activeAuthUrl ?? activeDeviceLogin.verificationUri,
                  buildMobileOAuthRedirectUri(activeAppScheme()),
                ).catch(() => undefined);
              }}
              className="flex-1 items-center justify-center rounded-xl border border-border bg-grouped-card py-2.5"
            >
              <Text className="font-goat-medium text-sm text-foreground">
                {gt("Open browser")}
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              onPress={handleCancelSignIn}
              className="items-center justify-center rounded-xl border border-border px-3.5 py-2.5"
            >
              <Text className="font-goat-medium text-sm text-foreground-muted">
                {gt("Cancel")}
              </Text>
            </Pressable>
          </View>
        </View>
      ) : snap.account ? (
        <View className="gap-2.5">
          {snap.account.machines.length > 0 ? (
            snap.account.machines.map((machine) => (
              <View
                key={machine.nodeId}
                testID={`mobile-account-machine-${machine.nodeId}`}
                className="flex-row items-center justify-between gap-2 rounded-2xl border border-border bg-card px-3.5 py-2.5 border-continuous"
              >
                <View className="flex-1 gap-0.5">
                  <Text className="font-goat-medium text-sm text-foreground" numberOfLines={1}>
                    {machine.name}
                  </Text>
                  <Text className="text-xs text-foreground-muted">
                    {machine.revokedAt
                      ? gt("Removed from machine")
                      : machine.online
                        ? gt("Online on your account")
                        : gt("Offline")}
                  </Text>
                </View>
                <Pressable
                  accessibilityRole="button"
                  disabled={busyMachineId !== null || !machine.online}
                  onPress={() => {
                    void handleRequestMachineApproval(machine);
                  }}
                  className="rounded-xl bg-foreground px-3 py-2"
                  style={{ opacity: busyMachineId !== null || !machine.online ? 0.5 : 1 }}
                >
                  <Text className="font-goat-medium text-xs text-background">
                    {busyMachineId === machine.nodeId ? gt("Requesting…") : gt("Connect")}
                  </Text>
                </Pressable>
              </View>
            ))
          ) : (
            <Text className="text-xs leading-relaxed text-foreground-muted">
              {gt("No online machines found on this account yet. Sign into GOAT Desktop with the same account or scan a QR code below.")}
            </Text>
          )}
          <Pressable
            accessibilityRole="button"
            testID="mobile-account-signout"
            onPress={() => {
              void handleSignOut();
            }}
            className="items-center justify-center rounded-xl border border-border py-2"
          >
            <Text className="font-goat-medium text-xs text-foreground-muted">
              {gt("Sign out")}
            </Text>
          </Pressable>
        </View>
      ) : (
        <View className="gap-2.5">
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Continue with Google")}
            testID="mobile-account-google-signin"
            disabled={props.disabled || snap.status === "signing_in"}
            onPress={() => {
              void handleGoogleSignIn();
            }}
            className="min-h-[44px] flex-row items-center justify-center gap-2 rounded-2xl bg-foreground px-4 py-2.5 border-continuous"
            style={{ opacity: props.disabled || snap.status === "signing_in" ? 0.6 : 1 }}
          >
            {snap.status === "signing_in" ? (
              <ActivityIndicator size="small" />
            ) : (
              <SymbolView
                name="globe"
                size={16}
                tintColorClassName="accent-background"
                type="monochrome"
              />
            )}
            <Text className="font-goat-semibold text-sm text-background">
              {snap.status === "signing_in" ? gt("Opening browser…") : gt("Continue with Google")}
            </Text>
          </Pressable>
          <Text className="text-xs leading-relaxed text-foreground-muted">
            {gt("Opens your system browser with PKCE security. New phones require 1-click approval on Desktop. QR pairing below always works without an account.")}
          </Text>
        </View>
      )}

      {snap.error ? (
        <Text
          testID="mobile-account-error"
          accessibilityLiveRegion="polite"
          className="text-xs leading-relaxed text-danger-foreground"
        >
          {snap.error}
        </Text>
      ) : null}
    </View>
  );
}

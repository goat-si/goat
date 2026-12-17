/**
 * Recessed Precision mobile sign-in & automatic Pen 2 machine discovery card.
 * Uses the system authentication browser for Google and AuthenticationServices for Apple.
 * Both providers use Keychain/Keystore storage and 6-digit SAS Desktop approval (T6).
 */
import Constants from "expo-constants";
import * as Haptics from "expo-haptics";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Linking, Platform, Pressable, View } from "react-native";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { runWithFinally } from "../../lib/asyncFinally";
import { useStableCallback } from "../../lib/useStableCallback";
import {
  buildDirectPkceOAuthUrl,
  buildMobileOAuthRedirectUri,
  createMobilePkceSession,
  isMobileOAuthCallbackLink,
  isNoBrowserAvailableError,
  mobileApprovalPollDeadlineMs,
  openSystemAuthBrowser,
  parseMobileOAuthCallback,
  pollSignedMobileDeviceTokenOnce,
  redeemMobileOAuthHandoff,
  resolveMobileOAuthScheme,
  sanitizeMobileAuthError,
  signInWithNativeApple,
  startSignedMobileDeviceLogin,
  type MobileDeviceLoginStart,
  type MobileDeviceTokenPayload,
  type PkceSession,
} from "../cloud/mobileOAuth";
import {
  MOBILE_CLOUD_NOISE_KEY,
  mobileCloudSession,
  type MobileCloudMachineEntry,
} from "../cloud/mobileCloudSession";
import { loadDevice } from "../../native/lazyNativeModules";
import { penPairingServices } from "../../connection/penPairingServices";
import { MobileAppleSignInButton } from "./MobileAppleSignInButton";

// Hermes does not inline process.env.APP_VARIANT; the embedded Expo config carries the scheme this build registered.
function activeAppScheme(): string {
  return resolveMobileOAuthScheme(Constants.expoConfig);
}

function formatSasCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  return digits.length === 6 ? `${digits.slice(0, 3)} ${digits.slice(3)}` : code;
}

async function resolveMobileDeviceName(): Promise<string> {
  const Device = await loadDevice().catch(() => null);
  return Device?.deviceName ?? (Platform.OS === "ios" ? "iPhone" : "Android");
}

function resolveMobilePlatform(): "ios" | "android" | "mobile" {
  if (Platform.OS === "ios") return "ios";
  if (Platform.OS === "android") return "android";
  return "mobile";
}

function isPendingApprovalPenError(err: unknown): boolean {
  const code = typeof err === "object" && err !== null ? (err as { code?: unknown }).code : undefined;
  return code === "ERR_PEN_REFUSED" || code === "ERR_PEN_OPEN";
}

function extractAuthCallbackUrl(
  browserResult: Awaited<ReturnType<typeof openSystemAuthBrowser>>,
): string | null {
  if (
    browserResult.type === "success" &&
    "url" in browserResult &&
    typeof browserResult.url === "string"
  ) {
    return browserResult.url;
  }
  return null;
}

/**
 * One Google sign-in attempt in the system browser: its device login, PKCE session and auth URL. An attempt takes one
 * callback, from the browser or (while paused on Android) from a link, and only while it is the current attempt.
 */
interface BrowserSignInFlow {
  readonly gen: number;
  readonly started: MobileDeviceLoginStart;
  readonly noiseKey: string;
  readonly pkce: PkceSession;
  readonly redirectUri: string;
  readonly authUrl: string;
  /** A callback was taken for this attempt; any later one is ignored. */
  consumed: boolean;
  /** A browser shows this attempt now; Continue does not open a second one. */
  browserOpen: boolean;
}

async function fetchAccountRoomKeyOverPen(
  opts: {
    readonly noiseKey: string;
    readonly nodeId: string;
    readonly noisePub: string;
    readonly relays: readonly string[];
  },
  expected: {
    readonly expectedAccountId: string;
    readonly expectedMeshId: string;
  },
): Promise<{ readonly roomKey: string; readonly relayUrl?: string } | null> {
  const res = await penPairingServices().fetchAccountRoomKey({
    noiseKey: opts.noiseKey,
    requestId: `rk-${Date.now()}`,
    nodeId: opts.nodeId,
    noisePub: opts.noisePub,
    relays: [...opts.relays],
    service: "goat2",
    timeoutMs: 4000,
  });
  if (res.status !== 200 || !res.roomKey) return null;
  // Fail-closed: require explicit non-empty accountId (and meshId when session has one) to match!
  if (!expected.expectedAccountId || !res.accountId || res.accountId !== expected.expectedAccountId) {
    throw new Error("Machine account did not match signed-in account.");
  }
  if (expected.expectedMeshId && (!res.meshId || res.meshId !== expected.expectedMeshId)) {
    throw new Error("Machine mesh did not match signed-in mesh.");
  }
  return {
    roomKey: res.roomKey,
    ...(res.relayUrl ? { relayUrl: res.relayUrl } : {}),
  };
}

async function registerAccountApprovedPenMachine(
  approvedMachine: MobileCloudMachineEntry,
  isSessionCurrent: () => boolean,
): Promise<void> {
  const { getMobilePenMachines } = await import("../../connection/penPairingPlatform");
  const machines = await getMobilePenMachines();
  await machines.registerAccountApprovedMachine({
    nodeId: approvedMachine.nodeId,
    noisePub: approvedMachine.noisePub,
    relays: approvedMachine.relays,
    fallbackLabel: approvedMachine.name,
    phoneKeyRef: MOBILE_CLOUD_NOISE_KEY,
    isSessionCurrent,
  });
}

export function MobileAccountSignInCard(props: { readonly disabled?: boolean }) {
  const gt = useSafeGT();
  const snap = useSyncExternalStore(
    mobileCloudSession.subscribe,
    mobileCloudSession.getSnapshot,
    mobileCloudSession.getSnapshot,
  );
  const [activeDeviceLogin, setActiveDeviceLogin] = useState<MobileDeviceLoginStart | null>(null);
  const [appleSigningIn, setAppleSigningIn] = useState(false);
  const [busyMachineId, setBusyMachineId] = useState<string | null>(null);
  const [cachedAssertionJson, setCachedAssertionJson] = useState<string | null>(null);
  const pollTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const approvalPollRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const approvalStartRef = useRef<{ readonly requestId: string; readonly atMs: number } | null>(null);
  const signInFlowGenRef = useRef(0);
  const appleFlowRef = useRef<number | null>(null);
  const browserFlowRef = useRef<BrowserSignInFlow | null>(null);
  // An Android attempt the browser left before it finished (#5593): Continue reopens it, Cancel ends it.
  const [pausedFlow, setPausedFlow] = useState<BrowserSignInFlow | null>(null);
  const approvalExpiredMessage = gt("The approval request expired. Tap Connect to try again.");
  const timedOutMessage = gt("Sign-in timed out. Try again.");

  useEffect(() => {
    void mobileCloudSession.restore().catch(() => undefined);
    return () => {
      if (appleFlowRef.current === signInFlowGenRef.current && mobileCloudSession.getSnapshot().status === "signing_in") {
        mobileCloudSession.setError("");
      }
      appleFlowRef.current = null;
      signInFlowGenRef.current += 1;
      browserFlowRef.current = null;
      if (pollTimerRef.current) {
        clearTimeout(pollTimerRef.current);
        pollTimerRef.current = null;
      }
      if (approvalPollRef.current) {
        clearTimeout(approvalPollRef.current);
        approvalPollRef.current = null;
      }
    };
  }, []);

  // Poll listed-client Noise_IK `GET /api/account/room-key` purely in memory (zero cache files)
  // sequentially while awaiting Desktop 1-click approval, registering the approved Pen machine first.
  useEffect(() => {
    if (approvalPollRef.current) {
      clearTimeout(approvalPollRef.current);
      approvalPollRef.current = null;
    }
    const pending = snap.pendingApproval;
    const machine = pending
      ? snap.account?.machines.find((m) => m.nodeId === pending.nodeId) ?? null
      : null;
    if (snap.status !== "awaiting_approval" || !pending || !machine) return;

    const expectedAccountId = snap.account?.accountId?.trim() ?? "";
    const expectedMeshId = snap.account?.meshId?.trim() ?? "";
    // Presence updates re-run this effect; the deadline belongs to the request, so it is fixed at its first poll.
    if (approvalStartRef.current?.requestId !== pending.requestId) {
      approvalStartRef.current = { requestId: pending.requestId, atMs: Date.now() };
    }
    const deadlineMs = mobileApprovalPollDeadlineMs(pending.expiresAt, approvalStartRef.current.atMs);

    let stopped = false;
    let inFlight = false;
    const expire = () => {
      stopped = true;
      // restore() leaves awaiting_approval for the signed-in machine list, where Connect asks again.
      void mobileCloudSession
        .restore()
        .then(() => mobileCloudSession.setError(approvalExpiredMessage))
        // Polling has stopped either way; a failed restore must still tell the user the request expired.
        .catch(() => mobileCloudSession.setError(approvalExpiredMessage));
    };
    const scheduleNext = () => {
      if (stopped) return;
      if (Date.now() >= deadlineMs) {
        expire();
        return;
      }
      approvalPollRef.current = setTimeout(() => {
        void checkApprovedOnce();
      }, 2500);
    };
    const checkApprovedOnce = async () => {
      if (stopped || inFlight) return;
      if (Date.now() >= deadlineMs) {
        expire();
        return;
      }
      inFlight = true;
      let connected = false;
      await runWithFinally(
        async () => {
          try {
            connected = await mobileCloudSession.completeApprovedMachineConnection({
              machine,
              fetchRoomKeyOverPen: (opts) =>
                fetchAccountRoomKeyOverPen(opts, {
                  expectedAccountId,
                  expectedMeshId,
                }),
              onConnected: async (approvedMachine, isSessionCurrent) => {
                await registerAccountApprovedPenMachine(approvedMachine, isSessionCurrent);
                if (isSessionCurrent()) {
                  void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
                }
              },
            });
          } catch (err: unknown) {
            // Still waiting for Desktop approval (ERR_PEN_REFUSED / 4401) stays quiet; surface registration errors.
            if (!isPendingApprovalPenError(err)) {
              mobileCloudSession.setError(sanitizeMobileAuthError(err));
            }
          }
        },
        () => {
          inFlight = false;
          if (!connected && !stopped) {
            scheduleNext();
          }
        },
      );
    };
    void checkApprovedOnce();
    return () => {
      stopped = true;
      if (approvalPollRef.current) {
        clearTimeout(approvalPollRef.current);
        approvalPollRef.current = null;
      }
    };
  }, [snap.status, snap.pendingApproval, snap.account, approvalExpiredMessage]);

  const stopPolling = () => {
    if (pollTimerRef.current) {
      clearTimeout(pollTimerRef.current);
      pollTimerRef.current = null;
    }
    setActiveDeviceLogin(null);
  };

  const endBrowserFlow = () => {
    browserFlowRef.current = null;
    setPausedFlow(null);
  };

  const handleCancelSignIn = () => {
    signInFlowGenRef.current += 1;
    endBrowserFlow();
    stopPolling();
    mobileCloudSession.setError("");
  };

  const finishSignIn = async ({ assertionJson, ...payload }: MobileDeviceTokenPayload) => {
    setCachedAssertionJson(assertionJson);
    await mobileCloudSession.applySignedInPayload(payload);
    void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
  };

  const startSignedTokenPolling = (started: MobileDeviceLoginStart, noiseKey: string, flowGen: number) => {
    let intervalMs = Math.max(2000, started.intervalSec * 1000);
    const pollStep = async () => {
      if (signInFlowGenRef.current !== flowGen) return;
      if (Date.now() >= started.expiresAtMs) {
        stopPolling();
        mobileCloudSession.setError(gt("Sign-in timed out. Try again."));
        return;
      }
      try {
        const outcome = await pollSignedMobileDeviceTokenOnce({
          noiseKey,
          deviceCode: started.deviceCode,
        });
        if (signInFlowGenRef.current !== flowGen) return;
        if (outcome.pending) {
          // RFC 8628 slow_down: back off by +5 seconds (capped at 30s).
          if (outcome.slowDown) {
            intervalMs = Math.min(30000, intervalMs + 5000);
          }
          pollTimerRef.current = setTimeout(() => {
            void pollStep();
          }, intervalMs);
          return;
        }
        stopPolling();
        await finishSignIn(outcome.payload);
      } catch (err: unknown) {
        if (signInFlowGenRef.current !== flowGen) return;
        stopPolling();
        mobileCloudSession.setError(sanitizeMobileAuthError(err));
      }
    };
    void pollStep();
  };

  const isCurrentFlow = (flow: BrowserSignInFlow) =>
    signInFlowGenRef.current === flow.gen && browserFlowRef.current === flow;

  const failBrowserFlow = (flow: BrowserSignInFlow, message: string) => {
    if (!isCurrentFlow(flow)) return;
    endBrowserFlow();
    stopPolling();
    mobileCloudSession.setError(message);
  };

  // Fail-closed: NEVER poll `/v1/device/token` before an allowlisted callback matching `pkce.state` AND a successful
  // handoff redemption. The attempt takes its first callback only; Cancel, a new attempt or unmount drop it.
  const completeBrowserFlow = async (flow: BrowserSignInFlow, callbackUrl: string) => {
    if (!isCurrentFlow(flow) || flow.consumed) return;
    flow.consumed = true;
    setPausedFlow(null);
    if (Date.now() >= flow.started.expiresAtMs) {
      failBrowserFlow(flow, timedOutMessage);
      return;
    }
    const verified = parseMobileOAuthCallback(callbackUrl, flow.redirectUri, flow.pkce.state);
    if (!verified.ok) {
      failBrowserFlow(flow, verified.error);
      return;
    }
    try {
      // Redeem the verified handoff code + PKCE verifier fail-closed before polling the signed token.
      await redeemMobileOAuthHandoff({
        deviceCode: flow.started.deviceCode,
        handoffCode: verified.code,
        codeVerifier: flow.pkce.codeVerifier,
      });
    } catch (err: unknown) {
      failBrowserFlow(flow, sanitizeMobileAuthError(err));
      return;
    }
    if (!isCurrentFlow(flow)) return;
    browserFlowRef.current = null;
    startSignedTokenPolling(flow.started, flow.noiseKey, flow.gen);
  };

  const openBrowserForFlow = async (flow: BrowserSignInFlow) => {
    if (!isCurrentFlow(flow) || flow.browserOpen || flow.consumed) return;
    if (Date.now() >= flow.started.expiresAtMs) {
      failBrowserFlow(flow, timedOutMessage);
      return;
    }
    flow.browserOpen = true;
    setPausedFlow(null);
    let browserResult: Awaited<ReturnType<typeof openSystemAuthBrowser>>;
    try {
      browserResult = await openSystemAuthBrowser(flow.authUrl, flow.redirectUri);
    } catch (err: unknown) {
      flow.browserOpen = false;
      // No browser to open the page in (#5608): say what to do instead of Expo's native error.
      failBrowserFlow(
        flow,
        isNoBrowserAvailableError(err)
          ? gt("No browser can open sign-in. Turn on or install a browser such as Chrome, then try again.")
          : sanitizeMobileAuthError(err),
      );
      return;
    }
    flow.browserOpen = false;
    if (!isCurrentFlow(flow)) return;
    const callbackUrl = extractAuthCallbackUrl(browserResult);
    if (callbackUrl !== null) {
      await completeBrowserFlow(flow, callbackUrl);
      return;
    }
    // Android answers "dismiss" whenever GOAT comes back to the front, through Back or through the app icon, so the
    // attempt stays open for Continue until it expires (#5593). iOS "cancel" is the person's own Cancel.
    if (
      Platform.OS === "android" &&
      browserResult.type === "dismiss" &&
      Date.now() < flow.started.expiresAtMs
    ) {
      setPausedFlow(flow);
      return;
    }
    failBrowserFlow(flow, gt("Sign-in was cancelled before verification completed."));
  };

  const handleContinueSignIn = () => {
    const flow = browserFlowRef.current;
    if (flow !== null) void openBrowserForFlow(flow);
  };

  const takeCallbackLink = useStableCallback((flow: BrowserSignInFlow, url: string) => {
    // A link from another attempt (or anywhere else) leaves this one waiting; only its own state may end it.
    if (isMobileOAuthCallbackLink(url, flow.redirectUri, flow.pkce.state)) {
      void completeBrowserFlow(flow, url);
    }
  });
  const expirePausedFlow = useStableCallback((flow: BrowserSignInFlow) =>
    failBrowserFlow(flow, timedOutMessage),
  );
  // A browser that finished after GOAT came back hands its callback over as a link; the paused attempt takes it
  // through the same checks. The attempt ends on its own when its device login expires.
  // oxlint-disable-next-line goat/react-effect-budget -- listens for the paused sign-in's callback link and expiry
  useEffect(() => {
    if (pausedFlow === null) return;
    const subscription = Linking.addEventListener("url", ({ url }) =>
      takeCallbackLink(pausedFlow, url),
    );
    const expiry = setTimeout(
      () => expirePausedFlow(pausedFlow),
      Math.max(0, pausedFlow.started.expiresAtMs - Date.now()),
    );
    return () => {
      subscription.remove();
      clearTimeout(expiry);
    };
  }, [pausedFlow, takeCallbackLink, expirePausedFlow]);

  const handleGoogleSignIn = async () => {
    if (props.disabled) return;
    const flowGen = ++signInFlowGenRef.current;
    endBrowserFlow();
    stopPolling();
    mobileCloudSession.setSigningIn();
    try {
      const deviceName = await resolveMobileDeviceName();
      const [{ noiseKey }, pkce] = await Promise.all([
        mobileCloudSession.ensurePhoneIdentity(),
        createMobilePkceSession(),
      ]);
      if (signInFlowGenRef.current !== flowGen) return;
      const started = await startSignedMobileDeviceLogin({
        noiseKey,
        provider: "google",
        deviceName,
      });
      if (signInFlowGenRef.current !== flowGen) return;
      setActiveDeviceLogin(started);
      const redirectUri = buildMobileOAuthRedirectUri(activeAppScheme());
      const authUrl = buildDirectPkceOAuthUrl({
        provider: "google",
        redirectUri,
        pkce,
        userCode: started.userCode,
      });
      const flow: BrowserSignInFlow = {
        gen: flowGen,
        started,
        noiseKey,
        pkce,
        redirectUri,
        authUrl,
        consumed: false,
        browserOpen: false,
      };
      browserFlowRef.current = flow;
      await openBrowserForFlow(flow);
    } catch (err: unknown) {
      if (signInFlowGenRef.current !== flowGen) return;
      endBrowserFlow();
      stopPolling();
      mobileCloudSession.setError(sanitizeMobileAuthError(err));
    }
  };

  const handleAppleSignIn = async () => {
    if (props.disabled || mobileCloudSession.getSnapshot().status === "signing_in") return;
    const flowGen = ++signInFlowGenRef.current;
    appleFlowRef.current = flowGen;
    endBrowserFlow();
    stopPolling();
    setAppleSigningIn(true);
    mobileCloudSession.setSigningIn();
    await runWithFinally(async () => {
      try {
        const [deviceName, { noiseKey }] = await Promise.all([
          resolveMobileDeviceName(),
          mobileCloudSession.ensurePhoneIdentity(),
        ]);
        if (signInFlowGenRef.current !== flowGen) return;
        const payload = await signInWithNativeApple({ deviceName, noiseKey });
        if (signInFlowGenRef.current !== flowGen) return;
        await finishSignIn(payload);
      } catch (error) {
        if (signInFlowGenRef.current !== flowGen) return;
        const cancelled = typeof error === "object" && error !== null && "code" in error &&
          error.code === "ERR_REQUEST_CANCELED";
        mobileCloudSession.setError(cancelled ? "" : gt("Sign-in could not be completed."));
      }
    }, () => {
      if (appleFlowRef.current === flowGen) appleFlowRef.current = null;
      if (signInFlowGenRef.current === flowGen) setAppleSigningIn(false);
    });
  };

  const handleRequestMachineApproval = async (machine: MobileCloudMachineEntry) => {
    if (!cachedAssertionJson) {
      mobileCloudSession.setError(gt("Sign in again to refresh device authorization."));
      return;
    }
    setBusyMachineId(machine.nodeId);
    await runWithFinally(
      async () => {
        try {
          const deviceName = await resolveMobileDeviceName();
          await mobileCloudSession.requestDesktopApproval({
            machine,
            assertionJson: cachedAssertionJson,
            deviceName,
            platform: resolveMobilePlatform(),
            requestId: `acct-${Date.now()}-${machine.nodeId.slice(0, 8)}`,
          });
          void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
        } catch (err: unknown) {
          mobileCloudSession.setError(sanitizeMobileAuthError(err));
        }
      },
      () => {
        setBusyMachineId(null);
      },
    );
  };

  const handleSignOut = async () => {
    signInFlowGenRef.current += 1;
    endBrowserFlow();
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
          <Text className="font-goat-medium text-2xs text-foreground-secondary">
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
              {pausedFlow !== null ? gt("Sign-in isn't finished") : gt("Finish sign-in in your browser")}
            </Text>
            {pausedFlow !== null ? null : <AppActivityIndicator size="small" />}
          </View>
          {pausedFlow !== null ? (
            <>
              <Text className="text-xs leading-relaxed text-foreground-muted">
                {gt("You came back to GOAT before sign-in finished. Continue where you left off, or cancel.")}
              </Text>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Continue signing in")}
                testID="mobile-account-continue-signin"
                onPress={handleContinueSignIn}
                className="min-h-[44px] items-center justify-center rounded-xl bg-foreground px-4 py-2.5"
              >
                <Text className="font-goat-semibold text-sm text-screen">
                  {gt("Continue signing in")}
                </Text>
              </Pressable>
            </>
          ) : null}
          <View className="flex-row gap-2">
            <Pressable
              accessibilityRole="button"
              onPress={() => {
                void handleGoogleSignIn();
              }}
              className="flex-1 items-center justify-center rounded-xl border border-border bg-grouped-card py-2.5"
            >
              <Text className="font-goat-medium text-sm text-foreground">
                {gt("Try again")}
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
                  <Text className="font-goat-medium text-xs text-screen">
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
            {snap.status === "signing_in" && !appleSigningIn ? (
              <AppActivityIndicator size="small" />
            ) : (
              <SymbolView
                name="globe"
                size={16}
                tintColorClassName="accent-screen"
                type="monochrome"
              />
            )}
            <Text className="font-goat-semibold text-sm text-screen">
              {snap.status === "signing_in" && !appleSigningIn ? gt("Opening browser…") : gt("Continue with Google")}
            </Text>
          </Pressable>
          <Text className="text-xs leading-relaxed text-foreground-muted">
            {gt("Opens a secure browser sign-in and returns you to GOAT when it finishes. New phones require 1-click approval on Desktop. QR pairing below always works without an account.")}
          </Text>
          <MobileAppleSignInButton
            disabled={Boolean(props.disabled) || snap.status === "signing_in"}
            onPress={() => void handleAppleSignIn()}
          />
          {appleSigningIn ? (
            <Text accessibilityLiveRegion="polite" className="text-xs text-foreground-muted">
              {gt("Signing in with Apple…")}
            </Text>
          ) : null}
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

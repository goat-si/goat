import { ListRow } from "../../components/ui/ListRow";
import * as Dialog from "../../components/ui/Dialog";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { CameraView, useCameraPermissions } from "expo-camera";
import * as Haptics from "expo-haptics";
import {
  StackActions,
  useIsFocused,
  useNavigation,
  useRoute,
  type StaticScreenProps,
} from "@react-navigation/native";
import type { EnvironmentId } from "@goat/contracts";
import { AsyncResult } from "effect/reactivity";
import * as Cause from "effect/Cause";
import { useAtomValue } from "@effect/atom-react";
import { diagnosePairingFailure, type PairingDiagnosis } from "@goat/client-runtime/connection";
import { useEffect, useRef, useState, type ComponentRef } from "react";
import { Keyboard, Linking, Platform, Pressable, StyleSheet, View } from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { cn } from "../../lib/cn";
import { useSafeGT } from "../../i18n/safeGT";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { SettingsScreen } from "../settings/components/SettingsScreen";
import { AppText as Text, AppTextInput, type AppTextInputProps } from "../../components/ui/AppText";
import { FrostedCutout } from "../../components/ui/FrostedCutout";
import { buildPairingUrl, extractPairingUrlFromQrPayload, looksLikeGoat2Pairing, parsePairingUrl } from "./pairing";
import { useRemoteConnections } from "../../state/use-remote-environment-registry";
import { SymbolView } from "../../components/ui/AppSymbol";
import { splitEnvironmentSections } from "./environmentSections";
import { environmentCatalog } from "../../connection/catalog";
import { useConnectionController } from "./useConnectionController";
import {
  type ConnectHubIntent,
  finishHubPairing,
  resolveConnectHubIntent,
  selectHubEnvironmentId,
} from "./connectHubIntent";
import { confirmHubRemoval } from "./confirmHubRemoval";
import { useStoredHubEnvironment } from "./useStoredHubEnvironment";
import { useConnectionsReady } from "../../state/workspace";
import { runWithFinally } from "../../lib/asyncFinally";
import { PairingDiagnostics } from "./PairingDiagnostics";
import {
  PairedPenMachinesSection,
  PairingViewCard,
  type PenIdentityState,
} from "./PairingViewCard";
import { isPenPairingQrPayload } from "../../connection/penRelays";
import { penPairingInviteKey, resolvePenPairingDeepLink } from "./penPairingLink";
import {
  createMobilePenPairing,
  getMobilePenMachines,
  PenPairingBusyError,
} from "../../connection/penPairingPlatform";
import type { PairingView } from "../../connection/penPairing";
import type { PenMachine } from "../../connection/penMachines";
import { leaveSettingsPage } from "../settings/settings-navigation";
import { workspaceHasColumns } from "../workspace/workspace-selection-store";

type ConnectionsNewRouteParams = {
  readonly mode?: string;
  readonly pairingUrl?: string;
  /** Pen pairing payload arriving from `goat2://pair?pen=<payload>` OS Camera QR scans. */
  readonly pen?: string;
  readonly autoConnect?: string;
  readonly routeFor?: EnvironmentId;
  /** Use the new route first: a pairing again for more access must replace the old session. */
  readonly preferRoute?: boolean;
  readonly intent?: "hub" | "change-hub" | "add-server";
  readonly replaceEnvironmentId?: EnvironmentId;
};

export function ConnectionsNewRouteScreen({
  route,
}: StaticScreenProps<ConnectionsNewRouteParams | undefined>) {
  const gt = useSafeGT();
  const {
    connectedEnvironments,
    connectionPairingUrl,
    onChangeConnectionPairingUrl,
    onConnectPress,
  } = useRemoteConnections();
  const navigation = useNavigation();
  const routeName = useRoute().name;
  const params = route.params ?? {};
  const controller = useConnectionController();
  const networkStatus = useAtomValue(environmentCatalog.networkStatusValueAtom);
  const savedHub = useStoredHubEnvironment();
  const catalogReady = useConnectionsReady();
  const pairingReady = savedHub.loaded && catalogReady;
  const { localEnvironments } = splitEnvironmentSections({
    connectedEnvironments,
    cloudEnvironments: null,
  });
  const resolvedIntent = resolveConnectHubIntent({
    ...params,
    savedEnvironmentCount: localEnvironments.length,
  });
  // Fixed once the saved environments are known, so a hub paired elsewhere while this sheet is
  // open cannot turn "Connect hub" into "Change hub" and remove that hub on the next success.
  const routeIdentity = JSON.stringify([
    params.mode,
    params.pairingUrl,
    params.pen,
    params.autoConnect,
    params.routeFor,
    params.intent,
    params.replaceEnvironmentId,
  ]);
  const [openedIntent, setOpenedIntent] = useState<{
    readonly routeIdentity: string;
    readonly intent: ConnectHubIntent;
  } | null>(null);
  const routeIntent = openedIntent?.routeIdentity === routeIdentity ? openedIntent.intent : null;
  if (pairingReady && routeIntent === null) {
    setOpenedIntent({ routeIdentity, intent: resolvedIntent });
  }
  const intent = routeIntent ?? resolvedIntent;
  const copy =
    intent === "hub"
      ? {
          title: gt("Pair a machine"),
          scanHint: gt(
            "In GOAT Desktop, open Settings → Machines → Devices, select Pair a device, then scan the QR code.",
          ),
        }
      : intent === "change-hub"
        ? {
            title: gt("Change machine"),
            scanHint: gt(
              "In GOAT Desktop, open Settings → Machines → Devices, select Pair a device, then scan the QR code. Your current machine is removed from this phone after the new one connects.",
            ),
          }
        : intent === "add-server"
          ? {
              title: gt("Pair another machine"),
              scanHint: gt(
                "In GOAT Desktop, open Settings → Machines → Devices, select Pair a device, then scan the QR code.",
              ),
            }
          : {
              title: gt("Add route"),
              scanHint: gt("Scan the code from goat pair or desktop Connections settings"),
            };
  const replaceEnvironmentId =
    params.replaceEnvironmentId ?? selectHubEnvironmentId(localEnvironments, savedHub.storedHubId);
  const replacedHubLabel =
    localEnvironments.find((environment) => environment.environmentId === replaceEnvironmentId)
      ?.environmentLabel ?? replaceEnvironmentId;
  // Deep-link prefill exists for development automation only. A production
  // link must not arrive with attacker-chosen host and token already filled.
  // Pen QR links (`goat2://pair?pen=<payload>`) are allowed in production because
  // they always require interactive 6-digit SAS code confirmation on both devices.
  const routePairingUrl = __DEV__ ? (params.pairingUrl?.trim() ?? "") : "";
  const routePenDeepLink = resolvePenPairingDeepLink(params.pen);
  const shouldAutoConnect =
    __DEV__ &&
    routePairingUrl.length > 0 &&
    (params.autoConnect === "1" || params.autoConnect === "true");
  const insets = useSafeAreaInsets();
  const [hostInput, setHostInput] = useState("");
  const [codeInput, setCodeInput] = useState("");
  const [isSubmitting, setIsSubmitting] = useState(false);
  const submittingRef = useRef(false);
  const attemptRef = useRef(0);
  const [pairingConnectionError, setPairingConnectionError] = useState<string | null>(null);
  const [advancedExpanded, setAdvancedExpanded] = useState(
    Boolean(params.routeFor || routePairingUrl),
  );
  const [diagnosis, setDiagnosis] = useState<PairingDiagnosis | null>(null);
  const [completionError, setCompletionError] = useState<string | null>(null);
  const [cameraPermission, requestCameraPermission] = useCameraPermissions();
  const screenFocused = useIsFocused();
  const [scannerLocked, setScannerLocked] = useState(false);
  // A good scan parks the camera so it can't re-read the code over later edits.
  const [scanComplete, setScanComplete] = useState(false);
  const attemptedAutoConnectRef = useRef<string | null>(null);
  const attemptedPenDeepLinkRef = useRef<string | null>(null);
  const mountedRef = useRef(true);
  const scrollViewRef = useRef<ComponentRef<typeof ScrollView> | null>(null);
  const penAttemptRef = useRef(0);
  // The link of the Pen pairing that is running or has paired. Its invite is used once the computer answers, so
  // submitting the same link again (Connect, or the return key after a paste) must not dial it: on a relay-less
  // QR that second dial fails as unreachable and would replace the paired card (#4774).
  const penHeldLinkRef = useRef<string | null>(null);
  const penMachinesLoadRef = useRef(0);
  const [penPairingView, setPenPairingView] = useState<PairingView | null>(null);
  const [penPairingError, setPenPairingError] = useState<string | null>(null);
  const [penIdentityState, setPenIdentityState] = useState<PenIdentityState>("idle");
  const [penCodeVerificationInput, setPenCodeVerificationInput] = useState("");
  const [penLinkInput, setPenLinkInput] = useState("");
  const [penMachines, setPenMachines] = useState<ReadonlyArray<PenMachine>>([]);
  const [penMachinesLoading, setPenMachinesLoading] = useState(false);
  const [penMachinesError, setPenMachinesError] = useState<string | null>(null);
  const [penRetryingIdentity, setPenRetryingIdentity] = useState(false);

  const headerIconColor = useUniwindTheme()["--color-icon"];

  const penPairingActive =
    penPairingView !== null &&
    (penPairingView.tag === "dialling" ||
      penPairingView.tag === "requesting" ||
      penPairingView.tag === "code" ||
      penPairingView.tag === "checking");
  const connectDisabled =
    isSubmitting || penPairingActive || !pairingReady || hostInput.trim().length === 0;
  const errorMessage = completionError ?? pairingConnectionError ?? savedHub.error;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      penAttemptRef.current += 1;
    };
  }, []);

  const refreshPenMachines = async (options?: { readonly showLoading?: boolean }) => {
    const loadId = ++penMachinesLoadRef.current;
    if (options?.showLoading) setPenMachinesLoading(true);
    await runWithFinally(
      async () => {
        try {
          const handle = await getMobilePenMachines();
          const list = await handle.list();
          if (!mountedRef.current) return;
          if (penMachinesLoadRef.current !== loadId) return;
          setPenMachines((prev) => (prev.length === 0 && list.length === 0 ? prev : list));
          setPenMachinesError((prev) => (prev === null ? prev : null));
        } catch (error) {
          if (!mountedRef.current || penMachinesLoadRef.current !== loadId) return;
          setPenMachinesError(
            error instanceof Error ? error.message : gt("Could not load paired machines."),
          );
        }
      },
      () => {
        if (mountedRef.current && penMachinesLoadRef.current === loadId) {
          setPenMachinesLoading((prev) => (prev ? false : prev));
        }
      },
    );
  };

  useEffect(() => {
    if (!screenFocused) return;
    void refreshPenMachines();
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Reload paired Pen machines on focus or route change.
  }, [screenFocused, routeIdentity]);

  useEffect(() => {
    navigation.setOptions({ title: copy.title });
  }, [navigation, copy.title]);

  // A replaced route or an unmounted form must not finish an earlier pairing attempt.
  useEffect(
    () => () => {
      attemptRef.current += 1;
      penAttemptRef.current += 1;
      submittingRef.current = false;
    },
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Route changes invalidate pending pairing attempts.
    [routeIdentity],
  );

  useEffect(() => {
    if (!connectionPairingUrl) return;
    const { host, code } = parsePairingUrl(connectionPairingUrl);
    // oxlint-disable-next-line react/set-state-in-effect -- A new pairing URL reseeds the editable host and code fields.
    setHostInput(host);
    setCodeInput(code);
  }, [connectionPairingUrl]);

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- Route changes invalidate the previous pairing form submission.
    setIsSubmitting(false);
    setPairingConnectionError(null);
    setDiagnosis(null);
    setCompletionError(null);
    setPenPairingView(null);
    setPenPairingError(null);
    setPenIdentityState("idle");
    setPenCodeVerificationInput("");
    setPenLinkInput("");
    penHeldLinkRef.current = null;
    if (routePairingUrl.length === 0) {
      return;
    }

    const { host, code } = parsePairingUrl(routePairingUrl);
    setHostInput(host);
    setCodeInput(code);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Route identity changes must reset the submission even when the pairing URL is unchanged.
  }, [routeIdentity, routePairingUrl]);

  const clearAttempt = () => {
    attemptRef.current += 1;
    submittingRef.current = false;
    setIsSubmitting(false);
    setPairingConnectionError(null);
    setDiagnosis(null);
    setCompletionError(null);
  };

  const revealPairingCardAtTop = () => {
    Keyboard.dismiss();
    scrollViewRef.current?.scrollTo?.({ y: 0, animated: true });
  };

  const startPenPairing = async (payload: string) => {
    const trimmed = payload.trim();
    if (!trimmed) return;
    const invite = penPairingInviteKey(trimmed);
    if (penHeldLinkRef.current === invite) {
      revealPairingCardAtTop();
      return;
    }
    penHeldLinkRef.current = invite;
    const attempt = ++penAttemptRef.current;
    const isCurrent = () => mountedRef.current && penAttemptRef.current === attempt;
    const release = () => {
      if (penAttemptRef.current === attempt) penHeldLinkRef.current = null;
    };

    clearAttempt();
    setScanComplete(true);
    setScannerLocked(false);
    setPenPairingError(null);
    setPenCodeVerificationInput("");
    setPenIdentityState("idle");
    setPenPairingView({ tag: "dialling", replacing: false });
    revealPairingCardAtTop();

    try {
      const penController = await createMobilePenPairing((view) => {
        if (!isCurrent()) return;
        if (view.tag === "superseded") return;
        setPenPairingView(view);
        if (view.tag === "code") {
          setPenCodeVerificationInput("");
        }
      });
      if (!isCurrent()) return;

      const finalView = await penController.pair(trimmed);
      if (finalView.tag !== "paired") release();
      if (!isCurrent()) return;
      if (finalView.tag !== "superseded") {
        setPenPairingView(finalView);
      }

      if (finalView.tag === "paired") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
        setPenIdentityState("identifying");
        await refreshPenMachines();
        if (!isCurrent()) return;

        let outcome: "completed" | "pending" | "refused" = "completed";
        try {
          const identified = await penController.identified();
          if (identified !== undefined) outcome = identified;
        } catch {
          outcome = "pending";
        }
        if (!isCurrent()) return;
        setPenIdentityState(outcome);
        await refreshPenMachines();
      } else if (finalView.tag === "refused") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      } else if (finalView.tag === "not-paired") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      }
    } catch (error) {
      release();
      if (!isCurrent()) return;
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      setPenPairingView(null);
      if (error instanceof PenPairingBusyError) {
        setPenPairingError(
          gt("Another pairing attempt is already in progress. Try again in a moment."),
        );
      } else {
        setPenPairingError(
          error instanceof Error ? error.message : gt("Failed to pair with this machine."),
        );
      }
    }
  };

  const handlePenScanAgain = () => {
    penAttemptRef.current += 1;
    penHeldLinkRef.current = null;
    setPenPairingView(null);
    setPenPairingError(null);
    setPenIdentityState("idle");
    setPenCodeVerificationInput("");
    setScanComplete(false);
    setScannerLocked(false);
  };

  const handlePenDone = () => {
    if (!navigation.canGoBack()) {
      navigation.dispatch(StackActions.replace("Home"));
    } else {
      leaveSettingsPage(navigation, workspaceHasColumns(), "SettingsEnvironments");
    }
  };

  const handleRetryPenIdentity = async () => {
    if (penRetryingIdentity) return;
    setPenRetryingIdentity(true);
    setPenMachinesError(null);
    await runWithFinally(
      async () => {
        try {
          const handle = await getMobilePenMachines();
          await handle.recoverMachineIdentities();
          if (!mountedRef.current) return;
          await refreshPenMachines();
        } catch (error) {
          if (!mountedRef.current) return;
          setPenMachinesError(
            error instanceof Error ? error.message : gt("Could not finish machine setup."),
          );
        }
      },
      () => {
        if (mountedRef.current) {
          setPenRetryingIdentity(false);
        }
      },
    );
  };

  const handleHostChange = (value: string) => {
    if (isPenPairingQrPayload(value)) {
      const trimmed = value.trim();
      setHostInput(trimmed);
      setCodeInput("");
      void startPenPairing(trimmed);
      return;
    }
    const pairing = parsePairingUrl(value);
    if (pairing.code) {
      setHostInput(pairing.host);
      setCodeInput(pairing.code);
    } else {
      setHostInput(value);
    }
    clearAttempt();
  };

  const handleCodeChange = (value: string) => {
    setCodeInput(value);
    clearAttempt();
  };

  const handlePenLinkChange = (value: string) => {
    setPenLinkInput(value);
    setPenPairingError(null);
    if (isPenPairingQrPayload(value)) {
      void startPenPairing(value.trim());
    }
  };

  const handlePenLinkSubmit = () => {
    const trimmed = penLinkInput.trim();
    if (!trimmed) return;
    if (isPenPairingQrPayload(trimmed)) {
      void startPenPairing(trimmed);
    } else {
      setPenPairingView(null);
      setPenPairingError(gt("Paste a valid GOAT Pen pairing link (goat2://pair?pen=…)."));
      revealPairingCardAtTop();
    }
  };

  const handleScanPress = async () => {
    if (submittingRef.current || !pairingReady) return;
    clearAttempt();
    const permission = await requestCameraPermission();
    if (permission.granted) {
      setScanComplete(false);
      return;
    }
    if (permission.canAskAgain) return;
    Dialog.alert(
      gt("Camera access needed"),
      gt("Camera access was denied for this app. Open Settings to enable it."),
      [
        { text: gt("Cancel"), style: "cancel" },
        { text: gt("Open Settings"), onPress: () => void Linking.openSettings() },
      ],
    );
  };

  const handleQrScan = ({ data }: { readonly data: string }) => {
    if (scannerLocked || scanComplete || submittingRef.current || !pairingReady || penPairingActive) {
      return;
    }

    if (isPenPairingQrPayload(data)) {
      void startPenPairing(data);
      return;
    }

    setScannerLocked(true);

    try {
      const pairingUrl = extractPairingUrlFromQrPayload(data);
      const { host, code } = parsePairingUrl(pairingUrl);
      setHostInput(host);
      setCodeInput(code);
      onChangeConnectionPairingUrl(pairingUrl);
      setScanComplete(true);
      setScannerLocked(false);
      void connectAndClose(pairingUrl);
    } catch (error) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      Dialog.alert(
        gt("Invalid QR code"),
        error instanceof Error ? error.message : gt("Scanned QR code was not recognized."),
      );
      setTimeout(() => {
        setScannerLocked(false);
      }, 600);
    }
  };

  const connectAndClose = async (pairingUrl: string, manual = false) => {
    if (submittingRef.current || !pairingReady) return;
    const attempt = ++attemptRef.current;
    const isCurrentAttempt = () => attemptRef.current === attempt;
    submittingRef.current = true;
    setIsSubmitting(true);
    setPairingConnectionError(null);
    setDiagnosis(null);
    setCompletionError(null);
    onChangeConnectionPairingUrl(pairingUrl);
    const handleConnectFailure = (error: unknown) => {
      const message =
        error instanceof Error ? error.message : gt("Failed to pair with the environment.");
      const isUnsupported =
        error !== null &&
        typeof error === "object" &&
        "reason" in error &&
        error.reason === "unsupported";
      if (isUnsupported) {
        Dialog.alert(gt("Client not supported"), message);
        return;
      }
      setPairingConnectionError(message);
      setDiagnosis(
        diagnosePairingFailure({
          host: parsePairingUrl(pairingUrl).host,
          error,
          networkStatus,
        }),
      );
      if (manual) setAdvancedExpanded(true);
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
    };
    const handleConnectRemovalFailed = () => {
      setCompletionError(
        gt("Connected to the new hub, but couldn't remove {hub}. Remove it from Environments.", {
          hub: replacedHubLabel ?? "",
        }),
      );
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
    };
    const confirmOldHubRemoval = (id: EnvironmentId) =>
      confirmHubRemoval(id, replacedHubLabel ?? id);
    await runWithFinally(
      async () => {
        const connectPromise =
          params.preferRoute === true
            ? onConnectPress(pairingUrl, params.routeFor, true)
            : onConnectPress(pairingUrl, params.routeFor);
        try {
          const result = await connectPromise;
          if (!isCurrentAttempt()) return;
          if (AsyncResult.isFailure(result)) {
            handleConnectFailure(Cause.squash(result.cause));
            return;
          }
          if (!AsyncResult.isSuccess(result)) return;
          onChangeConnectionPairingUrl("");

          // Persist before removing the old hub so other saved servers cannot become the hub.
          await savedHub.rememberHubEnvironment({ intent, pairedEnvironmentId: result.value });
          if (!isCurrentAttempt()) return;
          const completion = await finishHubPairing({
            pairedEnvironmentId: result.value,
            intent,
            replaceEnvironmentId,
            removeEnvironment: controller.removeEnvironment,
            confirmRemoval: confirmOldHubRemoval,
            isCurrent: isCurrentAttempt,
          });
          if (!isCurrentAttempt()) return;
          if (completion.removalFailed) {
            handleConnectRemovalFailed();
            return;
          }
          void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
          // Return to whatever opened the sheet. Replacing it with Home would
          // nest Home inside any sheet still below it.
          if (!navigation.canGoBack()) {
            navigation.dispatch(StackActions.replace("Home"));
          } else {
            // Added from the Settings list, the new environment shows on Environments.
            leaveSettingsPage(navigation, workspaceHasColumns(), "SettingsEnvironments");
          }
        } catch (error) {
          if (!isCurrentAttempt()) return;
          setCompletionError(
            error instanceof Error ? error.message : gt("Couldn't save the new hub."),
          );
          if (manual) setAdvancedExpanded(true);
        }
      },
      () => {
        if (isCurrentAttempt()) {
          submittingRef.current = false;
          setIsSubmitting(false);
        }
      },
    );
  };

  const handleSubmit = async () => {
    if (isPenPairingQrPayload(hostInput)) {
      await startPenPairing(hostInput.trim());
      return;
    }
    if (looksLikeGoat2Pairing(hostInput, codeInput)) {
      // GOAT 1's code exchange cannot reach a GOAT 2 computer; dialing it only ends in a misleading network or hub error.
      setDiagnosis(null);
      setPairingConnectionError(
        gt(
          "This looks like a GOAT 2 computer. Address and code are for GOAT 1 hubs. To pair GOAT 2, open Settings › Machines › Pair a device on the computer, then scan its QR code or paste its pairing link below.",
        ),
      );
      return;
    }
    await connectAndClose(buildPairingUrl(hostInput, codeInput), true);
  };

  useEffect(() => {
    if (!pairingReady || !shouldAutoConnect || attemptedAutoConnectRef.current === routeIdentity) {
      return;
    }

    attemptedAutoConnectRef.current = routeIdentity;
    void connectAndClose(routePairingUrl);
  }, [connectAndClose, routeIdentity, routePairingUrl, shouldAutoConnect, pairingReady]);

  useEffect(() => {
    if (
      !pairingReady ||
      routePenDeepLink === null ||
      attemptedPenDeepLinkRef.current === routeIdentity
    ) {
      return;
    }
    attemptedPenDeepLinkRef.current = routeIdentity;
    if (routePenDeepLink.valid) {
      void startPenPairing(routePenDeepLink.payload);
    } else {
      setPenPairingView(null);
      setPenPairingError(gt("Invalid pairing link. Scan the QR code again."));
      revealPairingCardAtTop();
    }
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Dial once per routeIdentity for goat2://pair?pen= deep links.
  }, [pairingReady, routeIdentity, routePenDeepLink]);

  return (
    <SettingsScreen
      formSheet={routeName === "ConnectionsNew" || routeName === "Pair"}
      title={copy.title}
      actions={
        advancedExpanded
          ? [
              {
                accessibilityLabel: isSubmitting ? gt("Connecting") : copy.title,
                loading: isSubmitting,
                icon: "checkmark",
                tintColor: headerIconColor,
                disabled: connectDisabled,
                onPress: () => {
                  void handleSubmit();
                },
              },
            ]
          : []
      }
    >
      <KeyboardAvoidingView
        behavior={Platform.OS === "android" ? "padding" : undefined}
        enabled={Platform.OS === "android"}
        className="flex-1"
      >
        <ScrollView
          ref={scrollViewRef}
          nestedScrollEnabled
          contentInsetAdjustmentBehavior="automatic"
          keyboardShouldPersistTaps="handled"
          // iOS scrolls the focused Address or Pen link field above the keyboard (#4775); Android has the avoiding view.
          automaticallyAdjustKeyboardInsets={Platform.OS === "ios"}
          showsVerticalScrollIndicator={false}
          className="flex-1"
          contentContainerStyle={{
            paddingHorizontal: 16,
            paddingTop: 4,
            paddingBottom: Math.max(insets.bottom, 18) + 18,
          }}
        >
        <View collapsable={false} className="gap-6.5">
          {penPairingView !== null || penPairingError !== null ? (
            <PairingViewCard
              view={penPairingView}
              error={penPairingError}
              identityState={penIdentityState}
              codeInput={penCodeVerificationInput}
              onChangeCodeInput={setPenCodeVerificationInput}
              onScanAgain={handlePenScanAgain}
              onDone={handlePenDone}
            />
          ) : null}

          <View collapsable={false} className="gap-2">
            <PairingScanCard
              disabled={isSubmitting || penPairingActive || !pairingReady}
              cameraActive={
                cameraPermission?.granted === true &&
                screenFocused &&
                !scanComplete &&
                pairingReady &&
                !isSubmitting &&
                !penPairingActive
              }
              onScan={handleQrScan}
              onScanPress={() => {
                void handleScanPress();
              }}
            />
            <Text className="px-4 text-sm leading-normal text-foreground-muted">
              {copy.scanHint}
            </Text>
            <Text className="px-4 text-sm leading-normal text-foreground-muted">
              {gt(
                "Camera access is only requested when you tap the scanner to read a pairing QR code.",
              )}
            </Text>
            <NoAccountPairingNotes />
          </View>

          <PairedPenMachinesSection
            machines={penMachines}
            loading={penMachinesLoading}
            error={penMachinesError}
            retrying={penRetryingIdentity}
            onRetryIdentity={() => {
              void handleRetryPenIdentity();
            }}
          />

          {diagnosis ? (
            <PairingDiagnostics
              diagnosis={diagnosis}
              errorMessage={errorMessage ?? gt("Failed to pair with the environment.")}
            />
          ) : null}
          {errorMessage ? (
            <Text
              accessibilityLiveRegion="polite"
              className="px-4 text-sm leading-normal text-danger-foreground"
            >
              {errorMessage}
            </Text>
          ) : null}

          <View collapsable={false} className="gap-2">
            <Pressable
              accessibilityRole="button"
              accessibilityState={{ expanded: advancedExpanded }}
              onPress={() => setAdvancedExpanded((expanded) => !expanded)}
              className="min-h-13 flex-row items-center justify-between rounded-[26px] border-continuous bg-grouped-card px-4 active:opacity-70"
            >
              <Text className="text-base text-foreground">{gt("Advanced")}</Text>
              <SymbolView
                name={advancedExpanded ? "chevron.up" : "chevron.down"}
                size={14}
                tintColorClassName="accent-chevron"
                type="monochrome"
              />
            </Pressable>
            {advancedExpanded ? (
              <>
                <Text className="px-4 text-sm font-goat-medium text-foreground-muted">
                  {gt("Enter address manually")}
                </Text>
                <View
                  collapsable={false}
                  className={cn(
                    "overflow-hidden rounded-[26px] border-continuous border bg-grouped-card",
                    pairingConnectionError ? "border-danger-foreground" : "border-transparent",
                  )}
                >
                  <PairingInputRow
                    label={gt("Address")}
                    keyboardType="url"
                    placeholder="192.168.1.100:3773"
                    value={hostInput}
                    onChangeText={handleHostChange}
                  />
                  <View className="ml-4 border-t border-border-subtle" />
                  <PairingInputRow
                    label={gt("Code")}
                    placeholder={gt("Pairing code")}
                    returnKeyType="go"
                    value={codeInput}
                    onChangeText={handleCodeChange}
                    onSubmitEditing={() => {
                      if (!connectDisabled) void handleSubmit();
                    }}
                  />
                </View>
                <Text className="px-4 text-sm leading-normal text-foreground-muted">
                  {gt(
                    "For machines on your local network or tailnet. The machine keeps its own provider credentials.",
                  )}
                </Text>
                <Text className="px-4 text-sm leading-normal text-foreground-muted">
                  {gt(
                    "Address and code pair a GOAT 1 hub. A GOAT 2 computer pairs with its QR code or pairing link.",
                  )}
                </Text>
                <Text className="px-4 pt-2 text-sm font-goat-medium text-foreground-muted">
                  {gt("Or paste a Pen pairing link")}
                </Text>
                <View
                  collapsable={false}
                  className="overflow-hidden rounded-[26px] border-continuous bg-grouped-card"
                >
                  <PairingInputRow
                    label={gt("Pen link")}
                    keyboardType="url"
                    placeholder="goat2://pair?pen=…"
                    returnKeyType="go"
                    value={penLinkInput}
                    onChangeText={handlePenLinkChange}
                    onSubmitEditing={handlePenLinkSubmit}
                  />
                </View>
                <Text className="px-4 text-sm leading-normal text-foreground-muted">
                  {gt(
                    "Paste a goat2://pair?pen=… link from GOAT Desktop to verify a 6-digit code without using the camera.",
                  )}
                </Text>
              </>
            ) : null}
          </View>
        </View>
        </ScrollView>
      </KeyboardAvoidingView>
    </SettingsScreen>
  );
}

const SCAN_CARD_HEIGHT = 250;

/**
 * Without an account there is no managed relay and no push (PRD Part 10 done condition 3; owner decision 2026-11-29):
 * the phone reaches the machine over Tailscale (or the same network), and alerts arrive only while GOAT is open.
 * Wording lifted from desktop Pair a device (settings.devices.anonTailscale / anonAlerts), which adapts GOAT 1
 * pairingDiagnosticsCopy.ts:21 and GoatBotLocalNotificationsSettings.tsx:51.
 */
function NoAccountPairingNotes() {
  const gt = useSafeGT();
  return (
    <>
      <Text className="px-4 text-sm leading-normal text-foreground-muted">
        {gt(
          "To pair over Tailscale, turn on Tailscale on both this phone and the machine, signed in to the same tailnet.",
        )}
      </Text>
      <Text className="px-4 text-sm leading-normal text-foreground-muted">
        {gt("Without an account, this phone gets alerts only while GOAT is open on it.")}
      </Text>
    </>
  );
}

const SCAN_RETICLE_SIZE = 150;
const SCAN_RETICLE_TOP = 36;
const SCAN_RETICLE_RADIUS = 28;

function PairingScanCard(props: {
  readonly disabled: boolean;
  readonly cameraActive: boolean;
  readonly onScan: (result: { readonly data: string }) => void;
  readonly onScanPress: () => void;
}) {
  const gt = useSafeGT();
  const light = useAppearancePreferences().themeAppearance === "light";
  return (
    <Pressable
      accessibilityRole={props.cameraActive ? undefined : "button"}
      accessibilityLabel={props.cameraActive ? undefined : gt("Scan QR code")}
      disabled={props.cameraActive || props.disabled}
      onPress={props.onScanPress}
      className="overflow-hidden rounded-[26px] border border-border bg-grouped-card border-continuous"
      style={{ height: SCAN_CARD_HEIGHT }}
    >
      {props.cameraActive ? (
        <>
          <CameraView
            active
            barcodeScannerSettings={{ barcodeTypes: ["qr"] }}
            onBarcodeScanned={props.onScan}
            style={StyleSheet.absoluteFill}
          />
          <FrostedCutout
            cutoutTop={SCAN_RETICLE_TOP}
            cutoutWidth={SCAN_RETICLE_SIZE}
            cutoutHeight={SCAN_RETICLE_SIZE}
            cutoutRadius={SCAN_RETICLE_RADIUS}
            appearance={light ? "light" : "dark"}
          />
        </>
      ) : null}

      <View
        pointerEvents="none"
        className="absolute inset-x-0 items-center gap-3.5"
        style={{ top: SCAN_RETICLE_TOP }}
      >
        <View
          className="items-center justify-center gap-2 border border-border bg-card border-continuous"
          style={{
            borderRadius: SCAN_RETICLE_RADIUS,
            height: SCAN_RETICLE_SIZE,
            width: SCAN_RETICLE_SIZE,
          }}
        >
          {props.cameraActive ? null : (
            <>
              <SymbolView
                name="qrcode.viewfinder"
                size={44}
                tintColorClassName="accent-icon-muted"
                type="monochrome"
                weight="light"
              />
              <Text className="font-goat-medium text-sm text-foreground-secondary">
                {gt("Tap to scan")}
              </Text>
            </>
          )}
        </View>
        <Text className="text-center text-sm text-foreground-muted">
          {gt("Scan QR code")}
        </Text>
      </View>
    </Pressable>
  );
}

function PairingInputRow({
  label,
  ...inputProps
}: Omit<AppTextInputProps, "accessibilityLabel" | "className"> & {
  readonly label: string;
}) {
  return (
    <View collapsable={false} className="min-h-[48px] flex-row items-center gap-3 px-4">
      <Text
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        className="w-20 text-base leading-[23px] text-foreground-muted"
      >
        {label}
      </Text>
      <AppTextInput
        {...inputProps}
        accessibilityLabel={label}
        autoCapitalize="none"
        autoCorrect={false}
        lineBreakModeIOS="middle"
        textAlignVertical="center"
        className="min-h-[48px] flex-1 self-stretch rounded-none border-0 bg-transparent p-0 text-base leading-[23px]"
      />
    </View>
  );
}

import Constants from "expo-constants";
import * as Device from "expo-device";
import { useCameraPermissions } from "expo-camera";
import * as Haptics from "expo-haptics";
import type { EnvironmentId } from "@goat2/contracts";
import { HeaderHeightContext } from "@react-navigation/elements";
import {
  StackActions,
  useIsFocused,
  useNavigation,
  useRoute,
  type StaticScreenProps,
} from "@react-navigation/native";
import { AsyncResult } from "effect/reactivity";
import * as Cause from "effect/Cause";
import { useAtomValue } from "@effect/atom-react";
import { diagnosePairingFailure, type PairingDiagnosis } from "@goat2/client-runtime/connection";
import { managedRelaySessionAtom } from "@goat2/client-runtime/relay";
import { settlePromise } from "@goat2/client-runtime/state/runtime";
import { isGoatConnectEnabled } from "@goat2/client/goat-connect";
import { use, useEffect, useRef, useState, type ComponentRef } from "react";
import { Keyboard, Linking, Platform, View } from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import * as Dialog from "../../components/ui/Dialog";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { AppText as Text } from "../../components/ui/AppText";
import { environmentCatalog } from "../../connection/catalog";
import type { PairingView } from "../../connection/penPairing";
import { createMobilePenPairing, getMobilePenMachines } from "../../connection/penPairingPlatform";
import { isPenPairingQrPayload } from "../../connection/penRelays";
import { useSafeGT } from "../../i18n/safeGT";
import { runWithFinally } from "../../lib/asyncFinally";
import { runtime } from "../../lib/runtime";
import { useNotificationPermissionStatus } from "../../lib/useNotificationPermissionStatus";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { useRemoteConnections } from "../../state/use-remote-environment-registry";
import { useConnectionsReady } from "../../state/workspace";
import { requestAgentNotificationPermission } from "../agent-awareness/notificationPermissions";
import { SettingsScreen } from "../settings/components/SettingsScreen";
import { leaveSettingsPage } from "../settings/settings-navigation";
import { QrApprovalSheet, type QrApprovalRequest } from "../qr-approval/QrApprovalSheet";
import { workspaceHasColumns } from "../workspace/workspace-selection-store";
import { confirmHubRemoval } from "./confirmHubRemoval";
import { type ConnectHubIntent, resolveConnectHubIntent, selectHubEnvironmentId } from "./connectHubIntent";
import { rememberAndReplaceHub, selectPairedPenHub, verifyPenRoute } from "./penHubPairing";
import { splitEnvironmentSections } from "./environmentSections";
import { buildPairingUrl, looksLikeGoat2Pairing, parsePairingUrl } from "./pairing";
import { classifyPairingInput, penChannelForVariant } from "./pairingClipboard";
import { clearConsumedPairingLink } from "./consumedPairingClipboard";
import { PairingDiagnostics } from "./PairingDiagnostics";
import { MobileAccountSignInCard } from "./MobileAccountSignInCard";
import {
  formatPenChannelMismatch,
  formatPenPairingError,
  formatRejectedPairingInput,
} from "./pairingErrorCopy";
import { PairingManualSection } from "./PairingManualSection";
import {
  NoAccountPairingNotes,
  PairingScanCard,
} from "./PairingScanCard";
import {
  PairedPenMachinesSection,
  PairingViewCard,
  type PenIdentityState,
} from "./PairingViewCard";
import { penPairingInviteKey, resolvePenPairingDeepLink } from "./penPairingLink";
import { IncomingPenLinkCard } from "./IncomingPenLinkCard";
import { useConnectionController } from "./useConnectionController";
import {
  readClipboardTextSafely,
  usePairedPenMachines,
  usePairingLifecycleGuards,
} from "./usePairingLifecycleGuards";
import { useStoredHubEnvironment } from "./useStoredHubEnvironment";
import {
  connectRouteIdentity,
  deriveCameraPermissionState,
  pairingScreenCopy,
  pairingViewAfterAttempt,
  type ConnectionsNewRouteParams,
} from "./connectionsNewRouteHelpers";

type PenPairingController = Awaited<ReturnType<typeof createMobilePenPairing>>;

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
  const savedRelaySession = useAtomValue(managedRelaySessionAtom);
  const hasAccount = isGoatConnectEnabled() && savedRelaySession !== null;
  const savedHub = useStoredHubEnvironment();
  const catalogReady = useConnectionsReady();
  const pairingReady = savedHub.loaded && catalogReady;
  const currentPenChannel = penChannelForVariant(Constants.expoConfig?.extra?.appVariant);
  const cameraAvailable = Device.isDevice !== false;
  const [notificationStatus, setNotificationStatus] = useNotificationPermissionStatus();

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
  const routeIdentity = connectRouteIdentity(params);
  const [openedIntent, setOpenedIntent] = useState<{
    readonly routeIdentity: string;
    readonly intent: ConnectHubIntent;
  } | null>(null);
  const routeIntent = openedIntent?.routeIdentity === routeIdentity ? openedIntent.intent : null;
  if (pairingReady && routeIntent === null) {
    setOpenedIntent({ routeIdentity, intent: resolvedIntent });
  }
  const intent = routeIntent ?? resolvedIntent;
  const copy = pairingScreenCopy(gt, intent);
  const selectingHub = intent === "hub" || intent === "change-hub";

  const replaceEnvironmentId =
    params.replaceEnvironmentId ?? selectHubEnvironmentId(localEnvironments, savedHub.storedHubId);
  const replacedHubLabel =
    localEnvironments.find((environment) => environment.environmentId === replaceEnvironmentId)
      ?.environmentLabel ?? replaceEnvironmentId;

  // Deep-link prefill exists for development automation only. Pen QR links (`goat2://pair?pen=…`)
  // are allowed in production because they require interactive 6-digit SAS confirmation on both devices.
  const routePairingUrl = __DEV__ ? (params.pairingUrl?.trim() ?? "") : "";
  const routePenDeepLink = resolvePenPairingDeepLink(params.pen, currentPenChannel);
  const penDeepLinkDeliveryKey = JSON.stringify([routeIdentity, params.linkDelivery ?? null]);
  const shouldAutoConnect =
    __DEV__ &&
    routePairingUrl.length > 0 &&
    (params.autoConnect === "1" || params.autoConnect === "true");

  const insets = useSafeAreaInsets();
  const headerHeight = use(HeaderHeightContext) ?? 56; // iOS Pair sheets have no header context; 56pt is its glass header.
  const [hostInput, setHostInput] = useState("");
  const [codeInput, setCodeInput] = useState("");
  const [lastEditedManualField, setLastEditedManualField] = useState<"hub" | "pen">("hub");
  const [isSubmitting, setIsSubmitting] = useState(false);
  const submittingRef = useRef(false);
  const attemptRef = useRef(0);
  const [pairingConnectionError, setPairingConnectionError] = useState<string | null>(null);
  const [advancedExpanded, setAdvancedExpanded] = useState(
    Boolean(params.routeFor || routePairingUrl),
  );
  const [diagnosis, setDiagnosis] = useState<PairingDiagnosis | null>(null);
  const [completionError, setCompletionError] = useState<string | null>(null);
  const [cameraPermission, requestCameraPermission, getCameraPermission] = useCameraPermissions();
  const screenFocused = useIsFocused();
  const [scannerLocked, setScannerLocked] = useState(false);
  // A good scan or manual cancel parks the camera so it cannot re-read over later edits.
  const [scanComplete, setScanComplete] = useState(false);
  const approvalScanParked = useRef(false);
  const [pastingClipboard, setPastingClipboard] = useState(false);
  const attemptedAutoConnectRef = useRef<string | null>(null);
  const [dismissedPenLink, setDismissedPenLink] = useState<string | null>(null);
  const [confirmedPenMachine, setConfirmedPenMachine] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const scrollViewRef = useRef<ComponentRef<typeof ScrollView> | null>(null);
  const scrollOffsetYRef = useRef<number | null>(null);
  const scrollTopRestYRef = useRef<number | null>(null);
  const penAttemptRef = useRef(0);
  const penControllerRef = useRef<PenPairingController | null>(null);
  const lastPenControllerRef = useRef<PenPairingController | null>(null);
  const pendingCancelRef = useRef<Promise<void>>(Promise.resolve());
  const penHeldLinkRef = useRef<string | null>(null);
  const resumingPenRef = useRef(false);

  const [penPairingView, setPenPairingView] = useState<PairingView | null>(null);
  const [penPairingError, setPenPairingError] = useState<string | null>(null);
  const [penIdentityState, setPenIdentityState] = useState<PenIdentityState>("idle");
  const [penCodeVerificationInput, setPenCodeVerificationInput] = useState("");
  const [lastPairingCode, setLastPairingCode] = useState<string | null>(null);
  const [networkPathNotice, setNetworkPathNotice] = useState<string | null>(null);
  const [penLinkInput, setPenLinkInput] = useState("");
  const [qrApprovalRequest, setQrApprovalRequest] = useState<QrApprovalRequest | null>(null);
  const {
    penMachines,
    pendingPenNodeIds,
    penMachinesLoading,
    penMachinesError,
    penRetryingIdentity,
    refreshPenMachines,
    handleRetryPenIdentity,
  } = usePairedPenMachines({
    screenFocused,
    routeIdentity,
    mountedRef,
    gt,
  });
  const pairedMachineRemoved = penPairingView?.tag === "paired" && penMachines.some(
    (machine) => machine.nodeId === penPairingView.machineNodeId && machine.refusedAt !== undefined,
  );
  const pendingPenNodeId = penPairingView?.tag === "pending-unresolved" ? penPairingView.nodeId : pendingPenNodeIds[0];
  const displayedPenView = (pairedMachineRemoved ? null : penPairingView) ??
    (pendingPenNodeId && !penPairingError ? { tag: "pending-unresolved", nodeId: pendingPenNodeId } as const : null);

  const headerIconColor = useUniwindTheme()["--color-icon"];
  const cameraPermissionState = deriveCameraPermissionState(cameraPermission);

  const penPairingActive =
    penPairingView !== null &&
    (penPairingView.tag === "dialling" ||
      penPairingView.tag === "requesting" ||
      penPairingView.tag === "code" ||
      penPairingView.tag === "checking");
  const connectDisabled =
    isSubmitting || penPairingActive || !pairingReady || hostInput.trim().length === 0;
  const penLinkSubmitDisabled =
    isSubmitting || penPairingActive || !pairingReady || penLinkInput.trim().length === 0;
  const errorMessage = completionError ?? pairingConnectionError ?? savedHub.error;
  const effectiveNetworkNotice =
    networkStatus === "offline"
      ? gt("This phone is offline. Reconnect to Wi-Fi or cellular to finish pairing.")
      : networkPathNotice;

  const cancelRunningPenController = (discardPending?: boolean): Promise<void> => {
    const activeController = penControllerRef.current;
    penControllerRef.current = null;
    if (activeController && typeof activeController.cancelActivePairing === "function") {
      const cancelling = activeController
        .cancelActivePairing({ discardPending: discardPending ?? !resumingPenRef.current })
        .catch(() => undefined);
      pendingCancelRef.current = pendingCancelRef.current.then(() => cancelling);
      return cancelling;
    }
    return pendingCancelRef.current;
  };

  // oxlint-disable-next-line goat/react-effect-budget -- Tracks mount lifecycle and discards any in-flight pairing on unmount so pairingBusy is never leaked.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      penAttemptRef.current += 1;
      void cancelRunningPenController();
    };
  }, []);

  usePairingLifecycleGuards({
    navigation: navigation as never,
    gt,
    mountedRef,
    cameraPermissionState,
    getCameraPermission,
    onCameraGrantedOnResume: () => { if (!approvalScanParked.current) setScanComplete(false); },
    onForegroundRefresh: () => {
      void refreshPenMachines();
    },
    penPairingActive,
    penPairingTag: penPairingView?.tag,
    onNetworkPathNotice: setNetworkPathNotice,
    onConfirmCancelPairing: () => {
      penAttemptRef.current += 1;
      penHeldLinkRef.current = null;
      return cancelRunningPenController(true);
    },
  });

  useEffect(() => {
    navigation.setOptions({ title: copy.title });
  }, [navigation, copy.title]);

  // A replaced route invalidates pending pairing attempts and discards any active Pen pairing.
  useEffect(
    () => () => {
      attemptRef.current += 1;
      penAttemptRef.current += 1;
      submittingRef.current = false;
      void cancelRunningPenController();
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
    setDismissedPenLink(null);
    setConfirmedPenMachine(null);
    setPenPairingError(null);
    setPenIdentityState("idle");
    setPenCodeVerificationInput("");
    setLastPairingCode(null);
    setNetworkPathNotice(null);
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

  const revealPairingCardAtTop = (fromManualField = false) => {
    Keyboard.dismiss();
    const currentY = scrollOffsetYRef.current;
    const isSheet = routeName === "ConnectionsNew" || routeName === "Pair";
    const fallbackTopY =
      Platform.OS === "ios" && insets.top > 0 ? -(isSheet ? 56 : insets.top + 56) : 0;
    const restTopY = scrollTopRestYRef.current ?? fallbackTopY;
    if (currentY === null) {
      if (!fromManualField) return;
      scrollViewRef.current?.scrollTo?.({ y: restTopY, animated: true });
      return;
    }
    if (currentY <= restTopY + 8) return;
    scrollViewRef.current?.scrollTo?.({ y: restTopY, animated: true });
  };

  const scrollManualInputIntoView = () => {
    scrollViewRef.current?.scrollToEnd?.({ animated: true });
  };

  const completeHubPairing = async (pairedEnvironmentId: EnvironmentId, isCurrent: () => boolean) => {
    const completion = await rememberAndReplaceHub({
      pairedEnvironmentId,
      intent,
      replaceEnvironmentId,
      remember: savedHub.rememberHubEnvironment,
      removeEnvironment: controller.removeEnvironment,
      confirmRemoval: (id) => confirmHubRemoval(id, replacedHubLabel ?? id),
      isCurrent,
    });
    if (completion !== "removal-failed") return completion === "done";
    setCompletionError(gt("Connected to the new hub, but couldn't remove {hub}. Remove it from Environments.", { hub: replacedHubLabel ?? "" }));
    void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
    return false;
  };

  const startPenPairing = async (input: string | { readonly resumeNodeId: string }, pastedText?: string, confirmedMachine: string | null = null) => {
    const resumeNodeId = typeof input === "string" ? undefined : input.resumeNodeId;
    const trimmed = typeof input === "string" ? input.trim() : "";
    if (!trimmed && !resumeNodeId) return;
    const classified = resumeNodeId ? null : classifyPairingInput(trimmed, { currentChannel: currentPenChannel });
    if (classified?.kind === "pen-link" && classified.channelMismatch !== null) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      setPenPairingView(null);
      setPenPairingError(formatPenChannelMismatch(classified.channelMismatch, gt));
      revealPairingCardAtTop();
      return;
    }
    const normalizedPayload = classified?.kind === "pen-link" ? classified.payload : trimmed;
    const invite = resumeNodeId ?? penPairingInviteKey(normalizedPayload);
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
    setLastPairingCode(null);
    setNetworkPathNotice(null);
    setPenIdentityState("idle");
    setConfirmedPenMachine(confirmedMachine);
    setPenPairingView({ tag: "dialling", replacing: false });
    revealPairingCardAtTop();

    try {
      await cancelRunningPenController();
      await pendingCancelRef.current;
      if (!isCurrent()) return;

      if (params.routeFor) await verifyPenRoute(params.routeFor, normalizedPayload, resumeNodeId, gt);
      if (!isCurrent()) return;

      const penController = await createMobilePenPairing((view) => {
        if (!isCurrent()) return;
        if (view.tag === "superseded") return;
        setPenPairingView(view);
        if (view.tag === "code") {
          setLastPairingCode(view.code);
          setPenCodeVerificationInput("");
        } else if (view.tag !== "checking") {
          setLastPairingCode(null);
        }
      });
      if (!isCurrent()) {
        if (typeof penController.cancelActivePairing === "function") {
          void penController.cancelActivePairing({ discardPending: true });
        }
        return;
      }
      penControllerRef.current = penController;
      lastPenControllerRef.current = penController;
      resumingPenRef.current = resumeNodeId !== undefined;

      let finalView: PairingView | undefined;
      if (resumeNodeId) finalView = await penController.resume(resumeNodeId);
      else finalView = await penController.pair(normalizedPayload);
      if (penControllerRef.current === penController) penControllerRef.current = null;
      if (!finalView) {
        release();
        if (!isCurrent()) return;
        setPenPairingView(null);
        void refreshPenMachines();
        return;
      }
      if (finalView.tag !== "paired") release();
      if (!isCurrent()) return;
      if (finalView.tag !== "superseded") setPenPairingView(pairingViewAfterAttempt(finalView, resumeNodeId));

      if (finalView.tag === "paired") {
        setLastPairingCode(null);
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
        // The invite is used up: a second paste of it could only be refused (#5667).
        if (pastedText !== undefined) void clearConsumedPairingLink(pastedText);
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
        const machines = await refreshPenMachines();
        if (selectingHub) {
          const saveError = await selectPairedPenHub({
            outcome,
            machineNodeId: finalView.machineNodeId,
            machines, refresh: refreshPenMachines,
            complete: (environmentId) => completeHubPairing(environmentId, isCurrent),
            fallbackError: gt("Couldn't save the new hub."),
            isCurrent,
          });
          if (saveError !== null) setCompletionError(saveError);
        }
        if (isCurrent()) setPenIdentityState(outcome);
      } else {
        if (resumeNodeId) void refreshPenMachines();
        if (["refused", "not-paired"].includes(finalView.tag)) {
          setLastPairingCode(null);
          void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
        }
      }
    } catch (error) {
      release();
      if (!isCurrent()) return;
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      setPenPairingView(null);
      setLastPairingCode(null);
      setPenPairingError(formatPenPairingError(error, gt));
    }
  };

  const resetPenPairingAndScanAgain = (options?: { readonly discardStuck?: boolean }) => {
    approvalScanParked.current = false;
    penAttemptRef.current += 1;
    penHeldLinkRef.current = null;
    setPenPairingView(null);
    setPenPairingError(null);
    setPenIdentityState("idle");
    setPenCodeVerificationInput("");
    setLastPairingCode(null);
    setNetworkPathNotice(null);
    setScanComplete(false);
    setScannerLocked(false);
    const lastController = lastPenControllerRef.current;
    const cancelTask = cancelRunningPenController(options?.discardStuck);
    if (options?.discardStuck) {
      pendingCancelRef.current = cancelTask.then(async () => {
        const controller = penPairingView && lastController ? lastController : await getMobilePenMachines();
        await controller.discardPending?.(displayedPenView?.tag === "pending-unresolved" ? displayedPenView.nodeId : undefined);
        await refreshPenMachines();
      }).catch(() => undefined);
    }
  };

  const handlePenScanAgain = () => {
    resetPenPairingAndScanAgain({ discardStuck: false });
  };

  const handlePenCancel = () => {
    resetPenPairingAndScanAgain({ discardStuck: true });
  };

  const handlePenDiscardPending = () => {
    resetPenPairingAndScanAgain({ discardStuck: true });
  };

  const handlePenDone = () => {
    if (!navigation.canGoBack()) {
      navigation.dispatch(StackActions.replace("Home"));
    } else {
      leaveSettingsPage(navigation, workspaceHasColumns(), "SettingsEnvironments");
    }
  };

  const handleEnableNotifications = async () => {
    const result = await settlePromise(() =>
      runtime.runPromise(requestAgentNotificationPermission),
    );
    if (result._tag === "Success" && result.value.type === "granted") {
      setNotificationStatus("enabled");
      return;
    }
    void Linking.openSettings();
  };

  const handleClassifiedInput = (raw: string, source: "qr" | "paste" | "pen-field") => {
    const fromManualField = source === "pen-field";
    const classified = classifyPairingInput(raw, { currentChannel: currentPenChannel });
    if (classified.kind === "mesh-join-approve" || classified.kind === "temp-web-approve") {
      // Ignore late frames from the unmounted camera until the user starts another scan.
      approvalScanParked.current = true;
      setPenPairingError(null);
      setScanComplete(true);
      setScannerLocked(false);
      setQrApprovalRequest(classified.kind === "mesh-join-approve"
        ? { kind: "mesh_join", payload: classified.payload }
        : { kind: "temp_web", payload: classified.payload });
      return true;
    }
    if (classified.kind === "pen-link") {
      if (classified.channelMismatch !== null) {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
        setPenPairingView(null);
        setPenPairingError(formatPenChannelMismatch(classified.channelMismatch, gt));
        revealPairingCardAtTop(fromManualField);
        return true;
      }
      setPenLinkInput(classified.payload);
      void startPenPairing(classified.payload, source === "paste" ? raw : undefined);
      return true;
    }
    if (classified.kind === "hub-link") {
      setHostInput(classified.host);
      setCodeInput(classified.code);
      onChangeConnectionPairingUrl(classified.pairingUrl);
      setScanComplete(true);
      setScannerLocked(false);
      void connectAndClose(classified.pairingUrl);
      return true;
    }
    void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
    setPenPairingView(null);
    setPenPairingError(formatRejectedPairingInput(classified, gt));
    revealPairingCardAtTop(fromManualField);
    return false;
  };

  const handlePastePairingLink = async () => {
    if (pastingClipboard || isSubmitting || penPairingActive || !pairingReady) return;
    setPastingClipboard(true);
    await runWithFinally(
      async () => {
        const result = await readClipboardTextSafely();
        if (!mountedRef.current) return;
        if (!result.ok) {
          setPenPairingView(null);
          setPenPairingError(
            result.reason === "not-pasted"
              ? gt(
                  "GOAT could not read a link from the clipboard. If iOS asks, choose Allow Paste, or paste the link under Advanced.",
                )
              : gt("Could not read the clipboard. Paste the link manually under Advanced."),
          );
          setAdvancedExpanded(true);
          revealPairingCardAtTop();
          return;
        }
        handleClassifiedInput(result.text, "paste");
      },
      () => {
        if (mountedRef.current) setPastingClipboard(false);
      },
    );
  };

  const handleHostChange = (value: string) => {
    setLastEditedManualField("hub");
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
    setLastEditedManualField("hub");
    setCodeInput(value);
    clearAttempt();
  };

  const handlePenLinkChange = (value: string) => {
    setLastEditedManualField("pen");
    setPenLinkInput(value);
    setPenPairingError(null);
    const classified = classifyPairingInput(value, { currentChannel: currentPenChannel });
    if (classified.kind === "pen-link" && classified.channelMismatch === null) {
      void startPenPairing(classified.payload);
    }
  };

  const handlePenLinkSubmit = () => {
    const trimmed = penLinkInput.trim();
    if (!trimmed) return;
    handleClassifiedInput(trimmed, "pen-field");
  };

  const handleScanPress = async () => {
    if (submittingRef.current || !pairingReady || !cameraAvailable) return;
    clearAttempt();
    const permission = await requestCameraPermission();
    if (permission.granted) {
      approvalScanParked.current = false;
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
    if (approvalScanParked.current || scannerLocked || scanComplete || submittingRef.current || !pairingReady || penPairingActive) {
      return;
    }

    setScannerLocked(true);
    const accepted = handleClassifiedInput(data, "qr");
    if (!accepted) {
      setTimeout(() => {
        if (mountedRef.current) setScannerLocked(false);
      }, 600);
    } else {
      setScannerLocked(false);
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

          if (!(await completeHubPairing(result.value, isCurrentAttempt))) return;
          void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
          if (!navigation.canGoBack()) {
            navigation.dispatch(StackActions.replace("Home"));
          } else {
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
    const classifiedHost = classifyPairingInput(hostInput, { currentChannel: currentPenChannel });
    if (classifiedHost.kind === "pen-link") {
      await startPenPairing(classifiedHost.payload);
      return;
    }
    if (classifiedHost.kind === "sas-code" && codeInput.trim().length === 0) {
      setDiagnosis(null);
      setPairingConnectionError(formatRejectedPairingInput(classifiedHost, gt));
      return;
    }
    if (looksLikeGoat2Pairing(hostInput, codeInput)) {
      setDiagnosis(null);
      setPairingConnectionError(
        gt(
          "This looks like a GOAT 2 computer. Address and code are for GOAT 1 hubs. To pair GOAT 2, open Settings › Machines › Devices that can connect › Pair a device on the computer, then scan its QR code or paste its pairing link below.",
        ),
      );
      return;
    }
    await connectAndClose(buildPairingUrl(hostInput, codeInput), true);
  };

  const headerSubmitsPen =
    (lastEditedManualField === "pen" && penLinkInput.trim().length > 0) ||
    (hostInput.trim().length === 0 && penLinkInput.trim().length > 0);
  const headerActionDisabled = headerSubmitsPen ? penLinkSubmitDisabled : connectDisabled;

  useEffect(() => {
    if (!pairingReady || !shouldAutoConnect || attemptedAutoConnectRef.current === routeIdentity) {
      return;
    }

    attemptedAutoConnectRef.current = routeIdentity;
    void connectAndClose(routePairingUrl);
  }, [connectAndClose, routeIdentity, routePairingUrl, shouldAutoConnect, pairingReady]);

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
                disabled: headerActionDisabled,
                onPress: () => {
                  if (headerSubmitsPen) {
                    handlePenLinkSubmit();
                  } else {
                    void handleSubmit();
                  }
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
          keyboardDismissMode="on-drag"
          automaticallyAdjustKeyboardInsets={Platform.OS === "ios"}
          showsVerticalScrollIndicator={false}
          scrollEventThrottle={64}
          onScroll={(event) => {
            const y = event.nativeEvent.contentOffset.y;
            scrollOffsetYRef.current = y;
            const topInset = event.nativeEvent.contentInset?.top;
            if (Platform.OS === "ios" && typeof topInset === "number" && topInset > 0) {
              scrollTopRestYRef.current = -topInset;
            } else if (scrollTopRestYRef.current === null && y <= 0) {
              scrollTopRestYRef.current = y;
            }
          }}
          className="flex-1"
          contentContainerStyle={{
            paddingHorizontal: 16,
            paddingTop: Platform.OS === "ios" && (routeName === "ConnectionsNew" || routeName === "Pair") ? headerHeight + 8 : 8,
            paddingBottom: Math.max(insets.bottom, 18) + 18,
          }}
        >
          <View collapsable={false} className="gap-6.5">
            {routePenDeepLink && dismissedPenLink !== penDeepLinkDeliveryKey ? (
              <IncomingPenLinkCard key={penDeepLinkDeliveryKey} link={routePenDeepLink}
                disabled={!pairingReady || !screenFocused || isSubmitting || penPairingActive}
                onCancel={() => setDismissedPenLink(penDeepLinkDeliveryKey)}
                onConfirm={(payload, machine) => {
                  setDismissedPenLink(penDeepLinkDeliveryKey);
                  void startPenPairing(payload, undefined, machine);
                }}
              />
            ) : null}
            {displayedPenView !== null || penPairingError !== null ? (
              <PairingViewCard
                view={displayedPenView}
                error={penPairingError}
                identityState={penIdentityState}
                codeInput={penCodeVerificationInput}
                lastPairingCode={lastPairingCode}
                confirmedMachine={confirmedPenMachine}
                networkNotice={effectiveNetworkNotice}
                isOffline={networkStatus === "offline"}
                notificationStatus={notificationStatus}
                onChangeCodeInput={setPenCodeVerificationInput}
                onScanAgain={handlePenScanAgain}
                onCancelPairing={handlePenCancel}
                onDiscardPending={handlePenDiscardPending}
                onResume={pendingPenNodeId && displayedPenView?.tag === "pending-unresolved"
                  ? () => void startPenPairing({ resumeNodeId: pendingPenNodeId }) : undefined}
                onOpenSettings={() => void Linking.openSettings()}
                onEnableNotifications={() => void handleEnableNotifications()}
                onDone={selectingHub && penIdentityState === "identifying" ? undefined : handlePenDone}
              />
            ) : null}
            <MobileAccountSignInCard disabled={isSubmitting || penPairingActive} />
            <View collapsable={false} className="gap-2">
              <PairingScanCard
                disabled={isSubmitting || penPairingActive || !pairingReady}
                cameraActive={
                  cameraAvailable &&
                  cameraPermission?.granted === true &&
                  screenFocused &&
                  !scanComplete &&
                  qrApprovalRequest === null &&
                  pairingReady &&
                  !isSubmitting &&
                  !penPairingActive
                }
                cameraAvailable={cameraAvailable}
                cameraPermissionState={cameraPermissionState}
                pasting={pastingClipboard}
                onScan={handleQrScan}
                onScanPress={() => {
                  void handleScanPress();
                }}
                onCancelScan={() => setScanComplete(true)}
                onOpenSettings={() => void Linking.openSettings()}
                onPasteLink={() => {
                  void handlePastePairingLink();
                }}
                onEnterManual={() => {
                  setAdvancedExpanded(true);
                  scrollManualInputIntoView();
                }}
              />
              <Text className="px-4 text-sm leading-normal text-foreground-muted">
                {copy.scanHint}
              </Text>
              {cameraAvailable ? (
                <Text className="px-4 text-sm leading-normal text-foreground-muted">
                  {gt(
                    "Camera access is only requested when you tap the scanner to read a pairing QR code.",
                  )}
                </Text>
              ) : null}
              <NoAccountPairingNotes hasAccount={hasAccount} />
            </View>

            <PairedPenMachinesSection
              machines={penMachines.filter((machine) => !pendingPenNodeIds.includes(machine.nodeId))}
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

            <PairingManualSection
              expanded={advancedExpanded}
              onToggleExpanded={() => setAdvancedExpanded((expanded) => !expanded)}
              penLinkInput={penLinkInput}
              onChangePenLink={handlePenLinkChange}
              onSubmitPenLink={handlePenLinkSubmit}
              penSubmitDisabled={penLinkSubmitDisabled}
              hostInput={hostInput}
              codeInput={codeInput}
              onChangeHost={handleHostChange}
              onChangeCode={handleCodeChange}
              onSubmitHub={() => {
                void handleSubmit();
              }}
              hubSubmitDisabled={connectDisabled}
              isSubmitting={isSubmitting}
              hasHubError={pairingConnectionError !== null}
              onFocusPenInput={scrollManualInputIntoView}
              onFocusHubInput={scrollManualInputIntoView}
            />
          </View>
        </ScrollView>
      </KeyboardAvoidingView>
      {qrApprovalRequest !== null ? (
        <QrApprovalSheet
          request={qrApprovalRequest}
          onClose={() => setQrApprovalRequest(null)}
        />
      ) : null}
    </SettingsScreen>
  );
}

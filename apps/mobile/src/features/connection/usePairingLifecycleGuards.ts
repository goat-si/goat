import * as Clipboard from "expo-clipboard";
import { useEffect, useRef, useState } from "react";
import { AppState, BackHandler, Platform } from "react-native";

import * as Dialog from "../../components/ui/Dialog";
import type { PenMachine } from "../../connection/penMachines";
import type { PairingView } from "../../connection/penPairing";
import { getMobilePenMachines, subscribePenNetworkPath } from "../../connection/penPairingPlatform";
import { penPaths, type PenPathState } from "../../connection/penPaths";
import type { SafeGTFn } from "../../i18n/safeGT";
import { runWithFinally } from "../../lib/asyncFinally";
import type { CameraPermissionState } from "./PairingScanCard";

export function usePairedPenMachines(input: {
  readonly screenFocused: boolean;
  readonly routeIdentity: string;
  readonly mountedRef: { readonly current: boolean };
  readonly gt: SafeGTFn;
}) {
  const penMachinesLoadRef = useRef(0);
  const checkedRefusals = useRef(new WeakSet<PenPathState>());
  const [penMachines, setPenMachines] = useState<ReadonlyArray<PenMachine>>([]);
  const [pendingPenNodeIds, setPendingPenNodeIds] = useState<readonly string[]>([]);
  const [penMachinesLoading, setPenMachinesLoading] = useState(false);
  const [penMachinesError, setPenMachinesError] = useState<string | null>(null);
  const [penRetryingIdentity, setPenRetryingIdentity] = useState(false);

  const refreshPenMachines = async (options?: { readonly showLoading?: boolean }) => {
    const loadId = ++penMachinesLoadRef.current;
    if (options?.showLoading) setPenMachinesLoading(true);
    return runWithFinally(
      async () => {
        try {
          const handle = await getMobilePenMachines();
          const [list, pending] = await Promise.all([handle.list(), handle.listPendingNodeIds()]);
          if (!input.mountedRef.current) return;
          if (penMachinesLoadRef.current !== loadId) return list;
          setPenMachines((prev) => (prev.length === 0 && list.length === 0 ? prev : list));
          setPendingPenNodeIds(pending);
          setPenMachinesError((prev) => (prev === null ? prev : null));
          return list;
        } catch (error) {
          if (!input.mountedRef.current) return;
          if (penMachinesLoadRef.current !== loadId) return;
          setPenMachinesError(
            error instanceof Error ? error.message : input.gt("Could not load paired machines."),
          );
        }
      },
      () => {
        if (input.mountedRef.current && penMachinesLoadRef.current === loadId) {
          setPenMachinesLoading((prev) => (prev ? false : prev));
        }
      },
    );
  };

  useEffect(() => {
    if (!input.screenFocused) return;
    void refreshPenMachines();
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Reload paired Pen machines on focus or route change.
  }, [input.screenFocused, input.routeIdentity]);

  // oxlint-disable-next-line goat/react-effect-budget -- React to refusal on the live socket while the pairing screen stays open.
  useEffect(() => {
    if (!input.screenFocused || penMachines.length === 0) return;
    const checkRefusals = () => {
      for (const machine of penMachines) {
        const path = penPaths.get(machine.nodeId);
        if (
          !machine.environmentId || machine.refusedAt !== undefined ||
          (path.failure !== "not-admitted" && path.failure !== "not-listed") ||
          checkedRefusals.current.has(path)
        ) continue;
        checkedRefusals.current.add(path);
        void getMobilePenMachines()
          .then((handle) => handle.revalidateMachineIdentity(machine.nodeId, machine.phoneKeyRef))
          .then((outcome) => {
            if (outcome === "refused" && input.mountedRef.current) void refreshPenMachines();
          })
          .catch(() => undefined);
      }
    };
    checkRefusals();
    return penPaths.subscribe(checkRefusals);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Check only on focus, machine list changes, or a new socket refusal.
  }, [input.screenFocused, penMachines]);

  const handleRetryPenIdentity = async () => {
    if (penRetryingIdentity) return;
    setPenRetryingIdentity(true);
    setPenMachinesError(null);
    await runWithFinally(
      async () => {
        try {
          const handle = await getMobilePenMachines();
          await handle.recoverMachineIdentities();
          if (!input.mountedRef.current) return;
          await refreshPenMachines();
        } catch (error) {
          if (!input.mountedRef.current) return;
          setPenMachinesError(
            error instanceof Error ? error.message : input.gt("Could not finish machine setup."),
          );
        }
      },
      () => {
        if (input.mountedRef.current) {
          setPenRetryingIdentity(false);
        }
      },
    );
  };

  return {
    penMachines,
    pendingPenNodeIds,
    penMachinesLoading,
    penMachinesError,
    penRetryingIdentity,
    refreshPenMachines,
    handleRetryPenIdentity,
  };
}

const CLIPBOARD_READ_TIMEOUT_MS = 6_000;

export type ClipboardTextRead =
  | { readonly ok: true; readonly text: string }
  /**
   * `not-pasted`: iOS returned no text although the clipboard has some (the person chose Don't Allow Paste, or it
   * holds no plain text). `unreadable`: the read failed or, off iOS, hung.
   */
  | { readonly ok: false; readonly reason: "not-pasted" | "unreadable" };

/**
 * Reads the clipboard for Paste pairing link. On iOS the read waits while the system asks the person to allow the
 * paste, so it runs without a timer (#5652); the caller drops a late answer once the screen is gone. Elsewhere no
 * prompt holds the read, and one that hangs for `timeoutMs` counts as unreadable.
 */
export async function readClipboardTextSafely(
  timeoutMs = CLIPBOARD_READ_TIMEOUT_MS,
): Promise<ClipboardTextRead> {
  if (Platform.OS === "ios") return readIosClipboardText();
  let timer: ReturnType<typeof setTimeout> | null = null;
  try {
    const readPromise = Clipboard.getStringAsync().then(
      (text): ClipboardTextRead => ({ ok: true, text: text ?? "" }),
      (): ClipboardTextRead => ({ ok: false, reason: "unreadable" }),
    );
    const timeoutPromise = new Promise<ClipboardTextRead>((resolve) => {
      timer = setTimeout(() => resolve({ ok: false, reason: "unreadable" }), timeoutMs);
    });
    return await Promise.race([readPromise, timeoutPromise]);
  } catch {
    return { ok: false, reason: "unreadable" };
  } finally {
    if (timer !== null) clearTimeout(timer);
  }
}

async function readIosClipboardText(): Promise<ClipboardTextRead> {
  // hasStringAsync reads UIPasteboard.hasStrings and hasHTML, which never show the paste prompt.
  const hasText = await Clipboard.hasStringAsync().catch(() => null);
  try {
    const text = (await Clipboard.getStringAsync()) ?? "";
    if (text.length === 0 && hasText === true) return { ok: false, reason: "not-pasted" };
    return { ok: true, text };
  } catch {
    return { ok: false, reason: "unreadable" };
  }
}

interface PairingNavigationLike {
  readonly addListener?: (
    event: "beforeRemove",
    listener: (event: {
      preventDefault: () => void;
      readonly data: { readonly action: unknown };
    }) => void,
  ) => () => void;
  readonly dispatch: (action: never) => void;
  readonly canGoBack: () => boolean;
  readonly goBack: () => void;
}

/**
 * Keeps camera permission and paired machines fresh on foreground return, surfaces network-path
 * transitions during active Pen pairing, and guards Android Back / navigation removal so an
 * in-flight pairing cleanly discards its pending key before leaving.
 */
export function usePairingLifecycleGuards(input: {
  readonly navigation: PairingNavigationLike;
  readonly gt: SafeGTFn;
  readonly mountedRef: { readonly current: boolean };
  readonly cameraPermissionState: CameraPermissionState;
  readonly getCameraPermission?: () => Promise<{ readonly granted?: boolean } | null | undefined>;
  readonly onCameraGrantedOnResume: () => void;
  readonly onForegroundRefresh: () => void;
  readonly penPairingActive: boolean;
  readonly penPairingTag: PairingView["tag"] | undefined;
  readonly onNetworkPathNotice: (notice: string | null) => void;
  readonly onConfirmCancelPairing: () => Promise<void>;
}) {
  const allowLeaveRef = useRef(false);
  const leaveDialogOpenRef = useRef(false);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to native AppState to refresh camera permission and paired status after returning from Settings or background.
  useEffect(() => {
    if (typeof AppState?.addEventListener !== "function") return;
    const subscription = AppState.addEventListener("change", (nextState) => {
      if (nextState !== "active" || !input.mountedRef.current) return;
      if (typeof input.getCameraPermission === "function") {
        void Promise.resolve(input.getCameraPermission())
          .then((nextPerm) => {
            if (
              input.mountedRef.current &&
              nextPerm?.granted &&
              input.cameraPermissionState !== "granted"
            ) {
              input.onCameraGrantedOnResume();
            }
          })
          .catch(() => undefined);
      }
      input.onForegroundRefresh();
    });
    return () => {
      subscription?.remove?.();
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Rebind when permission getter or current permission state changes.
  }, [input.getCameraPermission, input.cameraPermissionState]);

  // oxlint-disable-next-line goat/react-effect-budget -- Observes native network path handoffs (Wi-Fi <-> cellular) during active pairing so the user gets honest feedback without losing the 6-digit code.
  useEffect(() => {
    if (!input.penPairingActive) {
      input.onNetworkPathNotice(null);
      return;
    }
    if (typeof subscribePenNetworkPath !== "function") return;
    return subscribePenNetworkPath((event) => {
      if (!input.mountedRef.current) return;
      if (!event.satisfied) {
        input.onNetworkPathNotice(
          input.gt("This phone is offline. Reconnect to Wi-Fi or cellular to finish pairing."),
        );
      } else {
        input.onNetworkPathNotice(
          input.gt("Network switched. Checking connection with GOAT Desktop…"),
        );
      }
    });
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Only subscribe while a Pen pairing attempt is active.
  }, [input.penPairingActive]);

  // oxlint-disable-next-line goat/react-effect-budget -- Guards Android hardware Back and stack removal while pairing is active so pending keys are discarded cleanly.
  useEffect(() => {
    if (!input.penPairingActive) {
      allowLeaveRef.current = false;
      return;
    }
    const promptLeave = (onConfirmLeave: () => void) => {
      if (leaveDialogOpenRef.current) return;
      leaveDialogOpenRef.current = true;
      const inCodeOrChecking =
        input.penPairingTag === "code" || input.penPairingTag === "checking";
      Dialog.alert(
        input.gt("Cancel pairing?"),
        inCodeOrChecking
          ? input.gt(
              "Leaving now will cancel this verification code. You will need a new QR code from GOAT Desktop to pair.",
            )
          : input.gt("Leaving now will cancel this pairing attempt."),
        [
          {
            text: input.gt("Keep waiting"),
            style: "cancel",
            onPress: () => {
              leaveDialogOpenRef.current = false;
            },
          },
          {
            text: input.gt("Cancel pairing"),
            style: "destructive",
            onPress: () => {
              leaveDialogOpenRef.current = false;
              allowLeaveRef.current = true;
              void input.onConfirmCancelPairing().finally(() => {
                onConfirmLeave();
              });
            },
          },
        ],
      );
    };

    const removeBeforeRemove =
      typeof input.navigation.addListener === "function"
        ? input.navigation.addListener("beforeRemove", (event) => {
            if (allowLeaveRef.current) return;
            event.preventDefault();
            promptLeave(() => {
              input.navigation.dispatch(event.data.action as never);
            });
          })
        : undefined;

    const backSub =
      Platform.OS === "android" && typeof BackHandler?.addEventListener === "function"
        ? BackHandler.addEventListener("hardwareBackPress", () => {
            if (allowLeaveRef.current) return false;
            promptLeave(() => {
              if (input.navigation.canGoBack()) input.navigation.goBack();
            });
            return true;
          })
        : undefined;

    return () => {
      removeBeforeRemove?.();
      backSub?.remove?.();
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Active pairing state controls back interception.
  }, [input.navigation, input.penPairingActive, input.penPairingTag]);
}

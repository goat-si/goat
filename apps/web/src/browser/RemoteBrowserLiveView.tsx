// Part 6A + Interactive Remote & Hosted Browser Live View:
// Renders live browser frames (`subscribe_preview_frames` with `surface: "browser"`) for BOTH:
//   (1) Remote threads (`thread.machine !== null`, relayed over Pen 2 `/mesh/panel_stream`), and
//   (2) Hosted web threads (`thread.machine === null` with `previewBridge === null` over WS/Pen).
// Provides full interactive browsing: navigation chrome (Back, Forward, Reload + Shift-click hard
// reload), editable URL / address bar & New Tab open flow (even when no remote tab is open yet),
// explicit Take Control / Release, and accurate `object-contain` pointer/drag/wheel/keyboard/paste
// input forwarding.
import type { ScopedThreadRef } from "@goat2/contracts";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import type { LiveViewInputEvent, MachineRef, PreviewFrameEvent } from "@goat2/contracts-rs";
import {
  type ClipboardEvent as ReactClipboardEvent,
  type CompositionEvent as ReactCompositionEvent,
  type FormEvent as ReactFormEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import { useOptionalHostClient } from "../host/HostProvider";
import type { HostClient } from "../host/client.ts";
import { findThreadCard, threadKey } from "../host/threadIdentity.ts";
import type { LogLine } from "../host/wire.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index";
import { useLatestRef } from "../lib/useLatest";
import { readGoat2PreviewBridge } from "../components/preview/previewBridge";
import {
  ArrowLeftIcon,
  ArrowRightIcon,
  GlobeIcon,
  MousePointerClickIcon,
  PlusIcon,
} from "../components/solar/index";
import { Button } from "../components/ui/button";
import { RefreshIcon } from "../components/ui/refresh-icon";
import { toastManager } from "../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { getClientSettings } from "../hooks/useSettings";
import { useRightPanelStore } from "../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  clearLiveViewControl,
  useDocumentVisible,
  useHostConnectionEpoch,
  useLiveDesktopFrame,
  useLiveViewControl,
} from "../preview-sessions/livePictureSource";
import { BrowserEnginePill } from "./BrowserEnginePill";
import { BrowserLiveMirrorCursor } from "../preview-sessions/BrowserLiveMirrorCursor";
import { RemoteBrowserImeSink } from "./RemoteBrowserImeSink";
import { latestBrowserEngineForTab } from "./browserEngineChoice";
import { useLocalMachineName } from "./localMachineName";
import {
  buildLiveKeyInputEvent,
  clampLiveWheelDelta,
  createLiveImeGuard,
  endLiveImeComposition,
  LIVE_POINTER_MOVE_INTERVAL_MS,
  liveModifiersBitmask,
  mapClientPointToLiveViewport,
  MAX_LIVE_CLICK_COUNT,
  mouseButtonFromPointer,
  remoteBrowserErrorMessage,
  remoteBrowserNoPictureState,
  resetLiveImeGuard,
  resolveRemoteBrowserAddressInput,
  sanitizeLiveInputText,
  shouldSendLivePointerMove,
  siteLabelForUrl,
  suppressLiveImeKey,
  type RemoteBrowserNoPictureState as NoPictureState,
} from "./remoteBrowserInput";
import {
  noteRemoteBrowserTabUrl,
  remoteBrowserTabLabelKey,
  replaceRemoteBrowserSurface,
  useRemoteBrowserTabLabels,
  useRemoteBrowserTabUrls,
} from "./remoteBrowserTabs";
import { resolveSearchUrlTemplate } from "./searchUrlTemplate";
import { latestThreadBrowserEngine } from "./ThreadBrowserEnginePill";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

/** A thread on another machine: its id there and the machine. */
export interface RemoteBrowserThread {
  readonly threadId: string;
  readonly machine: MachineRef;
}

/** The thread whose browser the live view shows: on another machine, or on the connected host (machine null). */
export interface BrowserLiveThread {
  readonly threadId: string;
  readonly machine: MachineRef | null;
}

const noopSubscribe = () => () => undefined;
const NO_CARDS: Readonly<Record<string, { readonly id: string; readonly machine?: MachineRef | null }>> = {};
const NO_LINES: ReadonlyArray<LogLine> = [];
// Fixed browser-grade stream cadence (constant across take/release so subKey never churns or revokes control).
const REMOTE_BROWSER_STREAM_OPTIONS = { maxWidth: 960, frameIntervalMs: 125 } as const;

/** The thread of a right-panel room when it runs on another machine; null for a local thread or no host. */
export function useRemoteBrowserThread(threadRef: ScopedThreadRef): RemoteBrowserThread | null {
  const client = useOptionalHostClient();
  const panelThread = threadRef.environmentId === GOAT2_ENVIRONMENT_ID ? threadRef.threadId : null;
  const card = useSyncExternalStore(
    client && panelThread ? client.subscribe : noopSubscribe,
    () => (client && panelThread ? findThreadCard(client.getSnapshot().state.cards ?? NO_CARDS, panelThread) : null),
    () => null,
  );
  const nodeId = card?.machine?.nodeId ?? null;
  const name = card?.machine?.name ?? null;
  const threadId = card?.id ?? null;
  // Primitives in, so a re-published card returns an equal value (callers key effects on its fields).
  return nodeId !== null && threadId !== null ? { threadId, machine: { nodeId, name: name ?? "" } } : null;
}

/**
 * A thread on the connected host when this window has no desktop preview bridge (hosted web over WS): its Browser tabs
 * show the host's live frames. Null with the bridge (the local <webview> draws them), no host, or no such card.
 */
export function useHostBrowserThread(threadRef: ScopedThreadRef): BrowserLiveThread | null {
  const client = useOptionalHostClient();
  const panelThread =
    readGoat2PreviewBridge() === null && threadRef.environmentId === GOAT2_ENVIRONMENT_ID ? threadRef.threadId : null;
  const threadId = useSyncExternalStore(
    client && panelThread ? client.subscribe : noopSubscribe,
    () => {
      if (!client || !panelThread) return null;
      const card = findThreadCard(client.getSnapshot().state.cards ?? NO_CARDS, panelThread);
      return card && !card.machine ? card.id : null;
    },
    () => null,
  );
  // Primitives in (callers key effects on its fields), as useRemoteBrowserThread.
  return threadId !== null ? { threadId, machine: null } : null;
}

/** The panel thread's log lines (its store key), for the engine pill. */
function usePanelThreadLines(client: HostClient | null, panelThreadKey: string): ReadonlyArray<LogLine> {
  return useSyncExternalStore(
    client ? client.subscribe : noopSubscribe,
    () => (client ? (client.getSnapshot().state.threads?.[panelThreadKey]?.lines ?? NO_LINES) : NO_LINES),
    () => NO_LINES,
  );
}

type RelayState = { readonly value: boolean | null };
const relayStates = new WeakMap<object, RelayState>();
const relaySubscribers = new WeakMap<object, (onChange: () => void) => () => void>();

/** Whether the connected host relays other machines' live views (host status remotePreview); null until known. */
function useHostRelaysRemotePreview(client: HostClient | null): boolean | null {
  let subscribe = noopSubscribe as (onChange: () => void) => () => void;
  if (client && typeof client.watchHostStatus === "function") {
    const existing = relaySubscribers.get(client);
    if (existing) subscribe = existing;
    else {
      subscribe = (onChange) =>
        client.watchHostStatus((status) => {
          // Omitted when false (an older host omits it too).
          relayStates.set(client, { value: status ? status.remotePreview === true : null });
          onChange();
        });
      relaySubscribers.set(client, subscribe);
    }
  }
  return useSyncExternalStore(
    subscribe,
    () => (client ? (relayStates.get(client)?.value ?? null) : null),
    () => null,
  );
}

type LiveFrame = Extract<PreviewFrameEvent, { type: "frame" }>;

const MESSAGE: Record<NoPictureState, WebTranslationKey> = {
  "relay-off": "browser.remote.relayOff",
  offline: "browser.remote.offline",
  connecting: "browser.remote.connecting",
  unsupported: "browser.remote.unsupported",
  waiting: "browser.remote.waiting",
  closed: "browser.remote.closed",
  private: "browser.remote.private",
  paused: "browser.remote.paused",
  stopped: "browser.remote.stopped",
  "capture-failed": "browser.remote.captureFailed",
};

interface RemoteBrowserLiveViewProps {
  readonly threadRef: ScopedThreadRef;
  /** The tab id on the thread's machine; null watches the thread's active tab there. */
  readonly tabId: string | null;
  /** True while the right panel is open with this tab active. */
  readonly visible: boolean;
  readonly thread: BrowserLiveThread;
}

export function RemoteBrowserLiveView({ threadRef, tabId, visible, thread }: RemoteBrowserLiveViewProps) {
  const imeForm1 = useImeSafeFormProps();
  const imeForm2 = useImeSafeFormProps();
  const t = useWebT();
  const client = useOptionalHostClient();
  const documentVisible = useDocumentVisible();
  const connected = useHostConnectionEpoch(client).startsWith("1:") && client !== null;
  const isRemote = thread.machine !== null;
  const hostRelays = useHostRelaysRemotePreview(client);
  // The host's own browser needs no relay.
  const relays = isRemote ? hostRelays : true;
  const localMachineName = useLocalMachineName();
  const machineName = thread.machine
    ? thread.machine.name.trim() || thread.machine.nodeId
    : (localMachineName ?? t("browser.live.thisHost"));
  const panelKey = scopedThreadKey(threadRef);
  const label = useRemoteBrowserTabLabels((state) =>
    tabId ? state.byTab[remoteBrowserTabLabelKey(panelKey, tabId)] : undefined,
  );
  const storedUrl = useRemoteBrowserTabUrls((state) =>
    tabId ? state.byTab[remoteBrowserTabLabelKey(panelKey, tabId)] : undefined,
  );
  const lines = usePanelThreadLines(client, threadRef.threadId);
  // This tab's latest recorded engine; without one, the thread's latest (host-reported on its screen_cell rows).
  const engineInfo = latestBrowserEngineForTab(lines, tabId) ?? latestThreadBrowserEngine(lines);
  // The client sends a remote preview only once the host said it relays one (watches.ts subscribePreviewFrameWatch).
  const watching = visible && documentVisible && connected && relays === true;
  const event = useLiveDesktopFrame(
    client,
    {
      threadId: thread.threadId,
      ...(thread.machine ? { machine: thread.machine } : {}),
      surface: "browser",
      ...(tabId ? { tabId } : {}),
    },
    watching,
    {
      ...REMOTE_BROWSER_STREAM_OPTIONS,
      useBinaryMedia: !thread.machine,
    },
  );
  const frame = event?.type === "frame" ? event : null;
  const state: NoPictureState | "live" =
    relays === false
      ? "relay-off"
      : !connected
        ? "offline"
        : frame
          ? "live"
          : event
            ? remoteBrowserNoPictureState((event as Exclude<PreviewFrameEvent, LiveFrame>).reason)
            : "connecting";

  const controlStoreThreadId = thread.machine
    ? threadKey(thread.threadId, thread.machine)
    : thread.threadId;
  const liveControlTarget =
    client && connected && relays === true
      ? {
          threadId: thread.threadId,
          ...(thread.machine ? { machine: thread.machine } : {}),
          surface: "browser" as const,
          ...(tabId ? { tabId } : {}),
        }
      : null;
  const liveControlStoreTarget = liveControlTarget
    ? {
        threadId: controlStoreThreadId,
        surface: "browser" as const,
        ...(tabId ? { tabId } : {}),
      }
    : null;
  const liveControl = useLiveViewControl(client, liveControlStoreTarget);
  const inControl = Boolean(
    liveControlTarget && state === "live" && liveControl?.controller === "you" && liveControl.canOperate,
  );
  const anotherViewer = Boolean(liveControlTarget && state === "live" && liveControl?.controller === "anotherViewer");
  const canNavigate = Boolean(
    client &&
      connected &&
      relays === true &&
      typeof client.liveViewNavigate === "function",
  );
  const canControl = Boolean(
    liveControlTarget &&
      state === "live" &&
      client &&
      typeof client.liveViewTakeControl === "function" &&
      typeof client.liveViewReleaseControl === "function",
  );

  // Address bar draft: tracks only user edits; falls back to persisted URL (or site label) when not editing.
  const [addressDraft, setAddressDraft] = useState<string | null>(null);
  const [openNewTabNext, setOpenNewTabNext] = useState(false);
  const [navigating, setNavigating] = useState(false);
  const [controlBusy, setControlBusy] = useState(false);

  const addressInputRef = useRef<HTMLInputElement | null>(null);
  const takeControlBtnRef = useRef<HTMLButtonElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const imeInputRef = useRef<HTMLTextAreaElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const [imeGuard] = useState(createLiveImeGuard);
  const lastMoveAtRef = useRef(0);
  const draggingRef = useRef(false);

  const focusInteractiveSink = () => {
    const ime = imeInputRef.current;
    if (ime) {
      ime.focus({ preventScroll: true });
      return;
    }
    stageRef.current?.focus();
  };

  const displayedAddress = addressDraft ?? storedUrl ?? (label && !openNewTabNext ? label : "");

  // Frame-first viewport dimensions so coordinate mapping stays accurate if the remote viewport resizes.
  const viewportWidth = frame?.viewportWidth ?? liveControl?.viewportWidth ?? frame?.width ?? 1280;
  const viewportHeight = frame?.viewportHeight ?? liveControl?.viewportHeight ?? frame?.height ?? 800;
  const frameWidth = frame?.width ?? viewportWidth;
  const frameHeight = frame?.height ?? viewportHeight;

  const sendLiveInput = (inputEvent: LiveViewInputEvent) => {
    if (!client || !liveControlTarget || typeof client.liveViewInput !== "function") return;
    const effectiveTabId = liveControl?.tabId ?? liveControlTarget.tabId;
    const inputTarget = {
      ...liveControlTarget,
      ...(effectiveTabId ? { tabId: effectiveTabId } : {}),
    };
    void Promise.resolve(
      client.liveViewInput({
        ...inputTarget,
        event: inputEvent,
      }),
    )
      .then((res) => {
        if (!res.ok && res.error?.reason === "not_in_control") {
          resetLiveImeGuard(imeGuard);
          clearLiveViewControl(client, {
            threadId: controlStoreThreadId,
            surface: "browser",
            ...(effectiveTabId ? { tabId: effectiveTabId } : {}),
          });
        }
      })
      .catch(() => undefined);
  };

  const handleTakeControl = (): Promise<boolean> => {
    if (!client || !liveControlTarget || controlBusy || !canControl) return Promise.resolve(false);
    resetLiveImeGuard(imeGuard);
    setControlBusy(true);
    return Promise.resolve(client.liveViewTakeControl(liveControlTarget))
      .then(
        (res) => {
          if (!res.ok) {
            toastManager.add({
              type: "error",
              title: t("browser.remote.takeControlFailed", { machine: machineName }),
              description: remoteBrowserErrorMessage(res, t("browser.remote.takeControlFailed", { machine: machineName })),
            });
            return false;
          }
          const ctrl = res.value?.liveViewControl;
          if (ctrl?.controller === "anotherViewer") {
            toastManager.add({
              type: "error",
              title: t("browser.remote.anotherViewer"),
            });
            return false;
          }
          focusInteractiveSink();
          return ctrl?.controller === "you";
        },
        (error) => {
          toastManager.add({
            type: "error",
            title: t("browser.remote.takeControlFailed", { machine: machineName }),
            description: remoteBrowserErrorMessage(error, t("browser.remote.takeControlFailed", { machine: machineName })),
          });
          return false;
        },
      )
      .finally(() => setControlBusy(false));
  };

  const handleReleaseControl = () => {
    if (!client || !liveControlTarget || controlBusy) return;
    resetLiveImeGuard(imeGuard);
    setControlBusy(true);
    const effectiveTabId = liveControl?.tabId ?? liveControlTarget.tabId;
    void Promise.resolve(
      client.liveViewReleaseControl({
        ...liveControlTarget,
        ...(effectiveTabId ? { tabId: effectiveTabId } : {}),
      }),
    )
      .then(
        (res) => {
          if (!res.ok) {
            toastManager.add({
              type: "error",
              title: t("browser.remote.releaseControlFailed", { machine: machineName }),
              description: remoteBrowserErrorMessage(res, t("browser.remote.releaseControlFailed", { machine: machineName })),
            });
          }
        },
        (error) => {
          toastManager.add({
            type: "error",
            title: t("browser.remote.releaseControlFailed", { machine: machineName }),
            description: remoteBrowserErrorMessage(error, t("browser.remote.releaseControlFailed", { machine: machineName })),
          });
        },
      )
      .finally(() => setControlBusy(false));
  };

  const dispatchToolbarInput = (inputEvent: LiveViewInputEvent) => {
    if (!canControl || !liveControlTarget) return;
    if (inControl) {
      sendLiveInput(inputEvent);
      return;
    }
    void handleTakeControl().then((acquired) => {
      if (acquired) {
        sendLiveInput(inputEvent);
      }
    });
  };

  const handleNavigateSubmit = (rawValue: string, forceNewTab = false) => {
    const trimmed = rawValue.trim();
    if (!trimmed || !canNavigate || !client || navigating) return;
    const normalized = resolveRemoteBrowserAddressInput(
      trimmed,
      resolveSearchUrlTemplate(getClientSettings()),
    );
    if (!normalized.ok) {
      toastManager.add({
        type: "error",
        title: t("browser.remote.navigateFailed", { machine: machineName }),
        description: t("browser.remote.addressPlaceholder", { machine: machineName }),
      });
      return;
    }
    const resolved = normalized.url;
    const openNewTab = forceNewTab || openNewTabNext;
    setNavigating(true);
    void Promise.resolve(
      client.liveViewNavigate({
        threadId: thread.threadId,
        ...(thread.machine ? { machine: thread.machine } : {}),
        ...(tabId && !openNewTab ? { tabId } : {}),
        url: resolved,
        ...(openNewTab ? { openNewTab: true } : {}),
      }),
    )
      .then(
        (res) => {
          if (!res.ok) {
            toastManager.add({
              type: "error",
              title: t("browser.remote.navigateFailed", { machine: machineName }),
              description: remoteBrowserErrorMessage(res, t("browser.remote.navigateFailed", { machine: machineName })),
            });
            return;
          }
          const returnedTabId = res.value?.liveViewControl?.tabId ?? tabId;
          const siteLabel = siteLabelForUrl(resolved);
          if (returnedTabId) {
            noteRemoteBrowserTabUrl(panelKey, returnedTabId, resolved, siteLabel);
          }
          setAddressDraft(null);
          setOpenNewTabNext(false);
          addressInputRef.current?.blur();
          if (returnedTabId && (openNewTab || tabId === null || returnedTabId !== tabId)) {
            if (isRemote && !openNewTab && returnedTabId !== tabId) {
              // Replacing the right-panel browser surface unmounts the old remote preview stream,
              // which synchronously releases Host B's stream-bound takeover lease. Clear any
              // cached `controller: "you"` state for this tab so the remounted view stays honest.
              clearLiveViewControl(client, {
                threadId: controlStoreThreadId,
                surface: "browser",
                tabId: returnedTabId,
              });
              clearLiveViewControl(client, {
                threadId: controlStoreThreadId,
                surface: "browser",
              });
            }
            if (openNewTab) {
              useRightPanelStore.getState().openBrowser(threadRef, returnedTabId);
            } else {
              replaceRemoteBrowserSurface(threadRef, tabId, returnedTabId);
            }
          }
        },
        (error) => {
          toastManager.add({
            type: "error",
            title: t("browser.remote.navigateFailed", { machine: machineName }),
            description: remoteBrowserErrorMessage(error, t("browser.remote.navigateFailed", { machine: machineName })),
          });
        },
      )
      .finally(() => setNavigating(false));
  };

  const handleAddressFormSubmit = (ev: ReactFormEvent<HTMLFormElement>) => {
    ev.preventDefault();
    void handleNavigateSubmit(addressDraft ?? displayedAddress);
  };

  const handleNewTabClick = () => {
    if (!canNavigate) return;
    setOpenNewTabNext(true);
    setAddressDraft("");
    addressInputRef.current?.focus();
    addressInputRef.current?.select();
  };

  const mapPointer = (clientX: number, clientY: number, clampToImage: boolean) => {
    const boxEl = imgRef.current ?? stageRef.current;
    if (!boxEl) return null;
    return mapClientPointToLiveViewport(
      boxEl.getBoundingClientRect(),
      clientX,
      clientY,
      frameWidth,
      frameHeight,
      viewportWidth,
      viewportHeight,
      { clampToImage },
    );
  };

  const handlePointerDown = (ev: ReactPointerEvent<HTMLDivElement>) => {
    if (!inControl) {
      // Explicit Take Control: clicking a view-only frame highlights the Take Control CTA rather
      // than silently preempting a running agent.
      takeControlBtnRef.current?.focus();
      return;
    }
    const point = mapPointer(ev.clientX, ev.clientY, false);
    if (!point) return;
    ev.preventDefault();
    focusInteractiveSink();
    if (typeof ev.currentTarget.setPointerCapture === "function") {
      try {
        ev.currentTarget.setPointerCapture(ev.pointerId);
      } catch {
        // Ignore capture failures in jsdom / synthetic events.
      }
    }
    draggingRef.current = true;
    lastMoveAtRef.current = ev.timeStamp;
    sendLiveInput({
      type: "mouse",
      action: "down",
      x: point.x,
      y: point.y,
      button: mouseButtonFromPointer(ev.button),
      buttons: ev.buttons & 7,
      clickCount: Math.min(MAX_LIVE_CLICK_COUNT, Math.max(1, ev.detail || 1)),
      modifiers: liveModifiersBitmask(ev),
    });
  };

  const handlePointerMove = (ev: ReactPointerEvent<HTMLDivElement>) => {
    if (!inControl) return;
    if (!shouldSendLivePointerMove(lastMoveAtRef.current, ev.timeStamp, LIVE_POINTER_MOVE_INTERVAL_MS)) {
      return;
    }
    const point = mapPointer(ev.clientX, ev.clientY, draggingRef.current);
    if (!point) return;
    lastMoveAtRef.current = ev.timeStamp;
    sendLiveInput({
      type: "mouse",
      action: "move",
      x: point.x,
      y: point.y,
      button: "none",
      buttons: ev.buttons & 7,
      clickCount: 0,
      modifiers: liveModifiersBitmask(ev),
    });
  };

  const handlePointerUp = (ev: ReactPointerEvent<HTMLDivElement>) => {
    if (!inControl) return;
    const wasDragging = draggingRef.current;
    draggingRef.current = false;
    if (typeof ev.currentTarget.releasePointerCapture === "function") {
      try {
        ev.currentTarget.releasePointerCapture(ev.pointerId);
      } catch {
        // Ignore when not captured.
      }
    }
    const point = mapPointer(ev.clientX, ev.clientY, wasDragging);
    if (!point) return;
    sendLiveInput({
      type: "mouse",
      action: "up",
      x: point.x,
      y: point.y,
      button: mouseButtonFromPointer(ev.button),
      buttons: ev.buttons & 7,
      clickCount: Math.min(MAX_LIVE_CLICK_COUNT, Math.max(1, ev.detail || 1)),
      modifiers: liveModifiersBitmask(ev),
    });
  };

  const handleKeyDown = (ev: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!inControl || ev.target !== ev.currentTarget) return;
    if (suppressLiveImeKey(imeGuard, "down", ev, ev.timeStamp)) return;
    const input = buildLiveKeyInputEvent("down", ev);
    if (!input) return;
    ev.preventDefault();
    ev.stopPropagation();
    sendLiveInput(input);
  };

  const handleKeyUp = (ev: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!inControl || ev.target !== ev.currentTarget) return;
    if (suppressLiveImeKey(imeGuard, "up", ev, ev.timeStamp)) return;
    const input = buildLiveKeyInputEvent("up", ev);
    if (!input) return;
    ev.preventDefault();
    ev.stopPropagation();
    sendLiveInput(input);
  };

  const handleCompositionEnd = (ev: ReactCompositionEvent<HTMLDivElement>) => {
    if (!inControl || ev.target !== ev.currentTarget) return;
    const text = endLiveImeComposition(imeGuard, ev.data, ev.timeStamp);
    if (!text) return;
    sendLiveInput({ type: "text", text });
  };

  const handlePaste = (ev: ReactClipboardEvent<HTMLDivElement>) => {
    if (!inControl || ev.target !== ev.currentTarget) return;
    const raw = ev.clipboardData?.getData("text/plain") ?? "";
    const text = sanitizeLiveInputText(raw);
    if (!text) return;
    ev.preventDefault();
    ev.stopPropagation();
    sendLiveInput({ type: "text", text });
  };

  const handleContextMenu = (ev: ReactMouseEvent<HTMLDivElement>) => {
    if (inControl) ev.preventDefault();
  };

  // Stable React 19 ref callback initialized once via useState (0 useEffect, 0 useCallback, 0 per-frame churn, React Compiler safe).
  const wheelDepsRef = useLatestRef({
    inControl,
    frameWidth,
    frameHeight,
    viewportWidth,
    viewportHeight,
    sendLiveInput,
  });
  const [stageRefCallback] = useState(() => (node: HTMLDivElement | null) => {
    stageRef.current = node;
    if (!node) return;
    const onWheel = (wheelEvent: WheelEvent) => {
      const deps = wheelDepsRef.current;
      if (!deps.inControl) return;
      const boxEl = imgRef.current ?? node;
      const point = mapClientPointToLiveViewport(
        boxEl.getBoundingClientRect(),
        wheelEvent.clientX,
        wheelEvent.clientY,
        deps.frameWidth,
        deps.frameHeight,
        deps.viewportWidth,
        deps.viewportHeight,
        { clampToImage: false },
      );
      if (!point) return;
      wheelEvent.preventDefault();
      wheelEvent.stopPropagation();
      deps.sendLiveInput({
        type: "wheel",
        x: point.x,
        y: point.y,
        deltaX: clampLiveWheelDelta(wheelEvent.deltaX),
        deltaY: clampLiveWheelDelta(wheelEvent.deltaY),
        modifiers: liveModifiersBitmask(wheelEvent),
      });
    };
    node.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      node.removeEventListener("wheel", onWheel);
      if (stageRef.current === node) stageRef.current = null;
    };
  });

  const navButtonsDisabled = !canControl || controlBusy || navigating;
  const showEmptyOpenForm = canNavigate && (state === "closed" || state === "waiting");

  return (
    <div
      className="flex min-h-0 flex-1 flex-col bg-background"
      data-goat2-remote-browser-tab={isRemote ? (tabId ?? "active") : undefined}
      data-goat2-host-browser-tab={isRemote ? undefined : (tabId ?? "active")}
      data-remote-browser-state={state}
    >
      {/* Navigation & Address Chrome — always available even when no remote tab is open yet */}
      <div
        className="flex h-10 min-h-10 shrink-0 items-center gap-1 border-b border-border/60 bg-background px-2 text-xs text-muted-foreground"
        data-remote-browser-toolbar=""
      >
        <div className="flex shrink-0 items-center gap-0.5" role="group" aria-label={t("browser.remote.title", { machine: machineName })}>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  type="button"
                  disabled={navButtonsDisabled}
                  aria-label={t("browser.remote.back")}
                  data-remote-browser-back=""
                  onClick={() => void dispatchToolbarInput({ type: "history", direction: "back" })}
                />
              }
            >
              <ArrowLeftIcon />
            </TooltipTrigger>
            <TooltipPopup>{t("browser.remote.back")}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  type="button"
                  disabled={navButtonsDisabled}
                  aria-label={t("browser.remote.forward")}
                  data-remote-browser-forward=""
                  onClick={() => void dispatchToolbarInput({ type: "history", direction: "forward" })}
                />
              }
            >
              <ArrowRightIcon />
            </TooltipTrigger>
            <TooltipPopup>{t("browser.remote.forward")}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  type="button"
                  disabled={navButtonsDisabled}
                  aria-label={t("browser.remote.reload")}
                  data-remote-browser-reload=""
                  onClick={(ev) =>
                    void dispatchToolbarInput({
                      type: "reload",
                      ...(ev.shiftKey ? { ignoreCache: true } : {}),
                    })
                  }
                />
              }
            >
              <RefreshIcon refreshing={navigating} />
            </TooltipTrigger>
            <TooltipPopup>{t("browser.remote.reloadTooltip")}</TooltipPopup>
          </Tooltip>
        </div>

        <BrowserEnginePill
          engine={engineInfo?.engine ?? "builtin"}
          choice={engineInfo?.choice ?? null}
          device={machineName}
          isRemote={isRemote}
        />

        <form {...imeForm1} onSubmit={handleAddressFormSubmit} className="flex min-w-0 flex-1 items-center gap-1">
          <div className="relative flex min-w-0 flex-1 items-center">
            <GlobeIcon className="pointer-events-none absolute left-2 size-3.5 text-muted-foreground/70" />
            <input
              ref={addressInputRef}
              type="text"
              value={displayedAddress}
              disabled={!canNavigate || navigating}
              aria-label={t("browser.remote.addressAria", { machine: machineName })}
              placeholder={
                navigating
                  ? t("browser.remote.opening", { machine: machineName })
                  : t("browser.remote.addressPlaceholder", { machine: machineName })
              }
              data-remote-browser-address-input=""
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              onFocus={(ev) => {
                if (addressDraft === null) {
                  setAddressDraft(storedUrl ?? (label && !openNewTabNext ? label : ""));
                }
                ev.currentTarget.select();
              }}
              onChange={(ev) => setAddressDraft(ev.currentTarget.value)}
              onBlur={() => {
                if (addressDraft !== null && addressDraft.trim() === "") {
                  setAddressDraft(null);
                  setOpenNewTabNext(false);
                }
              }}
              onKeyDown={(ev) => {
                if (ev.key === "Escape" && !isImeComposingEvent(ev)) {
                  setAddressDraft(null);
                  setOpenNewTabNext(false);
                  ev.currentTarget.blur();
                }
              }}
              className="h-7 w-full min-w-0 rounded-md border border-border/70 bg-muted/40 pl-7 pr-2 text-xs text-foreground placeholder:text-muted-foreground/70 focus:border-ring focus:bg-background focus:outline-none disabled:cursor-not-allowed disabled:opacity-50"
            />
          </div>
        </form>

        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                variant={openNewTabNext ? "secondary" : "ghost"}
                size="icon-xs"
                type="button"
                disabled={!canNavigate || navigating}
                aria-label={t("browser.remote.newTab", { machine: machineName })}
                data-remote-browser-new-tab=""
                onClick={handleNewTabClick}
              />
            }
          >
            <PlusIcon />
          </TooltipTrigger>
          <TooltipPopup>{t("browser.remote.newTab", { machine: machineName })}</TooltipPopup>
        </Tooltip>

        <span className="sr-only">{t("browser.remote.title", { machine: machineName })}</span>

        {canControl && !inControl ? (
          <Button
            ref={takeControlBtnRef}
            variant="outline"
            size="xs"
            type="button"
            disabled={controlBusy || anotherViewer}
            data-remote-browser-take-control=""
            onClick={() => void handleTakeControl()}
            className="shrink-0 gap-1"
          >
            <MousePointerClickIcon className="size-3" />
            <span>{anotherViewer ? t("browser.remote.anotherViewer") : t("browser.remote.takeControl")}</span>
          </Button>
        ) : !canControl && state === "live" ? (
          <span className="shrink-0 font-medium text-foreground">{t("browser.remote.live")}</span>
        ) : null}
      </div>

      {/* Active takeover indicator bar */}
      {inControl ? (
        <div
          data-remote-browser-control-banner=""
          className="flex shrink-0 items-center justify-between gap-2 border-b border-border/60 bg-muted/60 px-3 py-1 text-xs text-foreground"
        >
          <span className="flex min-w-0 items-center gap-1.5 truncate font-medium">
            <span className="size-1.5 shrink-0 rounded-full bg-foreground" aria-hidden />
            <span className="truncate">{t("browser.remote.controllingBanner", { machine: machineName })}</span>
          </span>
          <Button
            type="button"
            size="xs"
            variant="outline"
            disabled={controlBusy}
            data-remote-browser-release-control=""
            onClick={() => void handleReleaseControl()}
          >
            {t("browser.remote.releaseControl")}
          </Button>
        </div>
      ) : null}

      {/* Interactive Live Frame Stage or Actionable Empty/Status State */}
      <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden bg-muted/40 dark:bg-black/50">
        {frame ? (
          <div
            ref={stageRefCallback}
            tabIndex={inControl ? 0 : -1}
            data-remote-browser-stage=""
            data-live-view-interactive={inControl ? "true" : undefined}
            onPointerDown={handlePointerDown}
            onPointerMove={handlePointerMove}
            onPointerUp={handlePointerUp}
            onKeyDown={handleKeyDown}
            onKeyUp={handleKeyUp}
            onCompositionEnd={handleCompositionEnd}
            onPaste={handlePaste}
            onContextMenu={handleContextMenu}
            className={`relative flex size-full items-center justify-center outline-none ${
              inControl ? "cursor-default" : "cursor-pointer"
            }`}
          >
            <RemoteBrowserImeSink
              inputRef={imeInputRef}
              imeGuard={imeGuard}
              inControl={inControl}
              ariaLabel={t("browser.remote.frameAlt", { machine: machineName })}
              onInput={sendLiveInput}
            />
            <img
              ref={imgRef}
              data-remote-browser-frame=""
              src={"data:" + frame.mime + ";base64," + frame.data}
              width={frame.width}
              height={frame.height}
              alt={t("browser.remote.frameAlt", { machine: machineName })}
              draggable={false}
              className="h-full w-full select-none object-contain"
            />
            <BrowserLiveMirrorCursor threadId={controlStoreThreadId} tabId={tabId} humanInput={inControl} fit="contain" frameWidth={frameWidth} frameHeight={frameHeight} />
          </div>
        ) : (
          <div className="flex max-w-md flex-col items-center gap-3 px-6 text-center">
            <p role="status" className="text-sm leading-relaxed text-muted-foreground">
              {t(MESSAGE[state as NoPictureState], { machine: machineName })}
            </p>
            {showEmptyOpenForm ? (
              <form {...imeForm2}
                data-remote-browser-empty-open-form=""
                onSubmit={(ev) => {
                  ev.preventDefault();
                  const input = ev.currentTarget.elements.namedItem("remote-url") as HTMLInputElement | null;
                  void handleNavigateSubmit(input?.value ?? addressDraft ?? "");
                }}
                className="flex w-full max-w-sm items-center gap-1.5"
              >
                <input
                  name="remote-url"
                  type="text"
                  defaultValue=""
                  disabled={navigating}
                  aria-label={t("browser.remote.openUrlHint", { machine: machineName })}
                  placeholder={t("browser.remote.addressPlaceholder", { machine: machineName })}
                  spellCheck={false}
                  autoCapitalize="off"
                  autoCorrect="off"
                  className="h-8 min-w-0 flex-1 rounded-md border border-border bg-background px-2.5 text-xs text-foreground placeholder:text-muted-foreground/70 focus:border-ring focus:outline-none disabled:opacity-50"
                />
                <Button
                  type="submit"
                  size="sm"
                  variant="default"
                  disabled={navigating}
                  data-remote-browser-open-url=""
                >
                  {navigating
                    ? t("browser.remote.opening", { machine: machineName })
                    : t("browser.remote.openUrlAction")}
                </Button>
              </form>
            ) : null}
          </div>
        )}
      </div>
    </div>
  );
}

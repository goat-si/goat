// Part 6A + Interactive Remote & Hosted Browser Live View:
// Renders live browser frames (`subscribe_preview_frames` with `surface: "browser"`) for BOTH:
//   (1) Remote threads (`thread.machine !== null`, relayed over Pen 2 `/mesh/panel_stream`), and
//   (2) Hosted web threads (`thread.machine === null` with `previewBridge === null` over WS/Pen).
// Coordinates DPR-aware HD frameCap negotiation, explicit Take Control / Release, navigation
// chrome, and delegates interactive rAF-coalesced input + drag recovery to RemoteBrowserStage.
import type { ScopedThreadRef } from "@goat2/contracts";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import type { LiveViewInputEvent, PreviewFrameEvent } from "@goat2/contracts-rs";
import { type FormEvent as ReactFormEvent, useRef, useState } from "react";

import { useOptionalHostClient } from "../host/HostProvider";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index";
import { useStableCallback } from "../lib/useLatest";
import {
  clearLiveViewControl,
  useDocumentVisible,
  useHostConnectionEpoch,
  useLiveDesktopFrame,
  useLiveViewControl,
} from "../preview-sessions/livePictureSource";
import { RemoteBrowserEmptyState } from "./RemoteBrowserEmptyState";
import { RemoteBrowserStage } from "./RemoteBrowserStage";
import { RemoteBrowserToolbar } from "./RemoteBrowserToolbar";
import { latestBrowserEngineForTab } from "./browserEngineChoice";
import { useLocalMachineName } from "./localMachineName";
import {
  negotiateRemoteBrowserFrameCap,
  useDevicePixelRatio,
  type RemoteBrowserFrameCapRequest,
} from "./remoteBrowserFrameCap";
import {
  useHostBrowserThread,
  useHostRelaysRemotePreview,
  usePanelThreadLines,
  useRemoteBrowserThread,
  type BrowserLiveThread,
  type RemoteBrowserThread,
} from "./remoteBrowserHooks";
import {
  createLiveImeGuard,
  remoteBrowserNoPictureState,
  resetLiveImeGuard,
  type LiveViewportPoint,
  type RemoteBrowserNoPictureState as NoPictureState,
} from "./remoteBrowserInput";
import {
  buildDragRecoveryMouseUp,
  createLiveViewInputCoalescer,
  type ActiveLiveDrag,
} from "./remoteBrowserInputCoalescer";
import {
  executeNavigateRpc,
  executeReleaseControlRpc,
  executeTakeControlRpc,
} from "./remoteBrowserRpcActions";
import {
  remoteBrowserTabLabelKey,
  useRemoteBrowserTabLabels,
  useRemoteBrowserTabUrls,
} from "./remoteBrowserTabs";
import { latestThreadBrowserEngine } from "./ThreadBrowserEnginePill";

export { useHostBrowserThread, useRemoteBrowserThread, type BrowserLiveThread, type RemoteBrowserThread };

type LiveFrame = Extract<PreviewFrameEvent, { type: "frame" }>;

interface RemoteBrowserLiveViewProps {
  readonly threadRef: ScopedThreadRef;
  /** The tab id on the thread's machine; null watches the thread's active tab there. */
  readonly tabId: string | null;
  /** True while the right panel is open with this tab active. */
  readonly visible: boolean;
  readonly thread: BrowserLiveThread;
  /** Optional additive DPR-aware HD frameCap override; omitted negotiates from display DPR. */
  readonly frameCap?: RemoteBrowserFrameCapRequest;
}

function safeReleasePointerCapture(node: HTMLElement | null, pointerId: number | null): void {
  if (!node || pointerId === null || typeof node.releasePointerCapture !== "function") return;
  try {
    node.releasePointerCapture(pointerId);
  } catch {
    // Ignore when not captured or synthetic jsdom event.
  }
}

export function RemoteBrowserLiveView({ threadRef, tabId, visible, thread, frameCap }: RemoteBrowserLiveViewProps) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const documentVisible = useDocumentVisible();
  const connected = useHostConnectionEpoch(client).startsWith("1:") && client !== null;
  const isRemote = thread.machine !== null;
  const hostRelays = useHostRelaysRemotePreview(client);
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
  const engineInfo = latestBrowserEngineForTab(lines, tabId) ?? latestThreadBrowserEngine(lines);
  const displayDpr = useDevicePixelRatio();
  // Quantized DPR-aware HD frameCap (constant across take/release so subKey never churns or revokes control).
  const negotiatedCap = negotiateRemoteBrowserFrameCap(
    frameCap ? { ...frameCap, dpr: frameCap.dpr ?? displayDpr } : { dpr: displayDpr },
  );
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
      maxWidth: negotiatedCap.maxWidth,
      frameIntervalMs: negotiatedCap.frameIntervalMs,
      frameCap: { dpr: negotiatedCap.dpr, maxWidth: negotiatedCap.maxWidth, maxBytes: negotiatedCap.maxBytes },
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

  const [addressDraft, setAddressDraft] = useState<string | null>(null);
  const [openNewTabNext, setOpenNewTabNext] = useState(false);
  const [navigating, setNavigating] = useState(false);
  const [controlBusy, setControlBusy] = useState(false);

  const addressInputRef = useRef<HTMLInputElement | null>(null);
  const takeControlBtnRef = useRef<HTMLButtonElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const imeInputRef = useRef<HTMLTextAreaElement | null>(null);
  const [imeGuard] = useState(createLiveImeGuard);
  const [inputCoalescer] = useState(() => createLiveViewInputCoalescer());
  const draggingRef = useRef(false);
  const activeDragRef = useRef<ActiveLiveDrag | null>(null);

  const focusInteractiveSink = () => {
    const ime = imeInputRef.current;
    if (ime) {
      ime.focus({ preventScroll: true });
      return;
    }
    stageRef.current?.focus();
  };

  const displayedAddress = addressDraft ?? storedUrl ?? (label && !openNewTabNext ? label : "");
  const viewportWidth = frame?.viewportWidth ?? liveControl?.viewportWidth ?? frame?.width ?? 1280;
  const viewportHeight = frame?.viewportHeight ?? liveControl?.viewportHeight ?? frame?.height ?? 800;
  const frameWidth = frame?.width ?? viewportWidth;
  const frameHeight = frame?.height ?? viewportHeight;

  const dispatchRawLiveInput = (inputEvent: LiveViewInputEvent) => {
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
          draggingRef.current = false;
          activeDragRef.current = null;
          inputCoalescer.clear();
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

  const dispatchCoalescedLiveInput = useStableCallback((inputEvent: LiveViewInputEvent) => {
    if (!inControl) return;
    dispatchRawLiveInput(inputEvent);
  });

  const sendImmediateLiveInput = (inputEvent: LiveViewInputEvent) => {
    inputCoalescer.flush(dispatchCoalescedLiveInput);
    dispatchRawLiveInput(inputEvent);
  };

  const clearOrRecoverDrag = (
    targetNode: HTMLElement | null,
    canSendCleanup: boolean,
    point?: LiveViewportPoint | null,
    modifiers = 0,
  ) => {
    const prevDrag = activeDragRef.current;
    const wasDragging = draggingRef.current || prevDrag !== null;
    draggingRef.current = false;
    activeDragRef.current = null;
    if (!wasDragging) return;
    safeReleasePointerCapture(targetNode, prevDrag?.pointerId ?? null);
    if (canSendCleanup && prevDrag) {
      inputCoalescer.flush(dispatchCoalescedLiveInput);
      dispatchCoalescedLiveInput(buildDragRecoveryMouseUp(prevDrag, point, modifiers));
    }
  };

  const handleTakeControl = (): Promise<boolean> => {
    if (!client || !liveControlTarget || controlBusy || !canControl) return Promise.resolve(false);
    draggingRef.current = false;
    activeDragRef.current = null;
    inputCoalescer.clear();
    resetLiveImeGuard(imeGuard);
    return executeTakeControlRpc({
      client,
      liveControlTarget,
      machineName,
      t,
      onFocused: focusInteractiveSink,
      setControlBusy,
    });
  };

  const handleReleaseControl = () => {
    if (!client || !liveControlTarget || controlBusy) return;
    inputCoalescer.flush(dispatchCoalescedLiveInput);
    draggingRef.current = false;
    activeDragRef.current = null;
    resetLiveImeGuard(imeGuard);
    executeReleaseControlRpc({
      client,
      liveControlTarget,
      liveControl,
      machineName,
      t,
      setControlBusy,
    });
  };

  const dispatchToolbarInput = (inputEvent: LiveViewInputEvent) => {
    if (!canControl || !liveControlTarget) return;
    if (inControl) {
      sendImmediateLiveInput(inputEvent);
      return;
    }
    void handleTakeControl().then((acquired) => {
      if (acquired) {
        sendImmediateLiveInput(inputEvent);
      }
    });
  };

  const handleNavigateSubmit = (rawValue: string, forceNewTab = false) => {
    const trimmed = rawValue.trim();
    if (!trimmed || !canNavigate || !client || navigating) return;
    executeNavigateRpc({
      client,
      rawValue: trimmed,
      openNewTab: forceNewTab || openNewTabNext,
      thread,
      threadRef,
      tabId,
      panelKey,
      isRemote,
      controlStoreThreadId,
      machineName,
      t,
      setNavigating,
      onResetAddressDraft: () => {
        setAddressDraft(null);
        setOpenNewTabNext(false);
        addressInputRef.current?.blur();
      },
    });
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

  const navButtonsDisabled = !canControl || controlBusy || navigating;
  const showEmptyOpenForm = canNavigate && (state === "closed" || state === "waiting");

  return (
    <div
      className="flex min-h-0 flex-1 flex-col bg-background"
      data-goat2-remote-browser-tab={isRemote ? (tabId ?? "active") : undefined}
      data-goat2-host-browser-tab={isRemote ? undefined : (tabId ?? "active")}
      data-remote-browser-state={state}
    >
      <RemoteBrowserToolbar
        machineName={machineName}
        isRemote={isRemote}
        state={state}
        engineInfo={engineInfo}
        displayedAddress={displayedAddress}
        addressDraft={addressDraft}
        storedUrl={storedUrl}
        label={label}
        openNewTabNext={openNewTabNext}
        canNavigate={canNavigate}
        navigating={navigating}
        canControl={canControl}
        inControl={inControl}
        anotherViewer={anotherViewer}
        controlBusy={controlBusy}
        navButtonsDisabled={navButtonsDisabled}
        addressInputRef={addressInputRef}
        takeControlBtnRef={takeControlBtnRef}
        onAddressDraftChange={setAddressDraft}
        onOpenNewTabNextChange={setOpenNewTabNext}
        onAddressFormSubmit={handleAddressFormSubmit}
        onNewTabClick={handleNewTabClick}
        onDispatchToolbarInput={dispatchToolbarInput}
        onTakeControl={() => void handleTakeControl()}
        onReleaseControl={handleReleaseControl}
      />

      <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden bg-muted/40 dark:bg-black/50">
        {frame ? (
          <RemoteBrowserStage
            frame={frame}
            inControl={inControl}
            machineName={machineName}
            controlStoreThreadId={controlStoreThreadId}
            tabId={tabId}
            frameWidth={frameWidth}
            frameHeight={frameHeight}
            viewportWidth={viewportWidth}
            viewportHeight={viewportHeight}
            imeGuard={imeGuard}
            inputCoalescer={inputCoalescer}
            stageRef={stageRef}
            imeInputRef={imeInputRef}
            takeControlBtnRef={takeControlBtnRef}
            draggingRef={draggingRef}
            activeDragRef={activeDragRef}
            onFocusInteractiveSink={focusInteractiveSink}
            onDispatchRawInput={dispatchCoalescedLiveInput}
            onSendImmediateInput={sendImmediateLiveInput}
            onClearOrRecoverDrag={clearOrRecoverDrag}
            onSafeReleasePointerCapture={safeReleasePointerCapture}
          />
        ) : (
          <RemoteBrowserEmptyState
            state={state as NoPictureState}
            machineName={machineName}
            showEmptyOpenForm={showEmptyOpenForm}
            navigating={navigating}
            addressDraft={addressDraft}
            onNavigateSubmit={(raw) => void handleNavigateSubmit(raw)}
          />
        )}
      </div>
    </div>
  );
}

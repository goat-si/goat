// Stage Mode's shell adapter (Part 15 P15-4). Feeds the L3 feature (features/stage) from what the agent screen cards
// already read: preview cards (useComputerUseSessions, device hub sessions), the existing live frame pictures
// (PreviewSessionPicture: subscribePreviewFrames and device frames, nothing new), agent cursor events, the thread's
// screen receipts and todo list, and DeviceServiceState.bootedBy. Loaded only while a thread's stage is open
// (V1StartedThreadCanvas deferredSurface; apps/web/entryIsolation.ts keeps it out of the entry chunk), so a closed stage
// costs no subscription, timer or frame.
import { useId, useRef, useState, useSyncExternalStore } from "react";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { LogLine, TurnItem } from "@goat2/contracts-rs";
import {
  StageRail,
  StageViewport,
  pickStageSurface,
  stageActionRows,
  stageDeviceOwnership,
  stageKeystroke,
  type StageActionRow,
  type StageCopy,
  type StageHudState,
  type StageIcons,
  type StagePlanStep,
  type StageSurface,
} from "../features/stage/index.ts";
import { BrowserUseIcon, ComputerUseIcon, PhoneUseIcon, type SurfaceUseKind } from "../components/icons/SurfaceUseIcons.tsx";
import { LockIcon, PresentationIcon, RotateCcwIcon, SquareIcon, XIcon } from "../components/solar/index.tsx";
import "../i18n/groups/stage.ts";
import "../i18n/groups/stageMode.ts";
import "../i18n/groups/devices.ts";
import { useWebT } from "../i18n/index.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useLatestRef } from "../lib/useLatest.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { useDeviceState } from "../state/device.ts";
import { useEscapeLayer } from "../cua/useEscapeLayer.ts";
import { escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { subscribeHostAgentCursors, useAgentCursorForTab, useDesktopAgentCursor } from "../browser/agentCursorStore.ts";
import { useExplicitTakeoverTabs } from "../browser/personHold.ts";
import { deriveComposerTasksPresentation } from "../composer/threadComposerBanners.ts";
import { surfaceActivityActionForToken, surfaceActivityVerbKey } from "../timeline/surfaceActivityChips.ts";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { shownCardTarget } from "./shownCardTarget.ts";
import { normalizeBrowserDomain, useComputerUseSessions } from "./useComputerUseSessions.ts";
import { browserLiveTabId } from "./browserLiveTabId.ts";
import { extractRuntimeTabId } from "../host/agentCursor.ts";
import { threadKey, threadKeyParts } from "../host/threadIdentity.ts";
import { deviceSessionsToPreviewCards } from "./DevicePreviewCard.tsx";
import { PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import { DeviceLiveView } from "../device/DeviceLiveView.tsx";
import { useLiveViewControl } from "./livePictureSource.ts";
import { isBrowserCardTakenOver, runtimeTabIdForCard } from "./surfaceStopControls.ts";
import { useDesktopHolds } from "./desktopHolds.ts";
import { usePreviewCardControls } from "./previewCardControls.ts";
import { cuaReleaseBrowserLease, cuaYield } from "./cuaYield.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

const EMPTY_LINES: ReadonlyArray<LogLine> = [];
// One ref function per client, so the stage pane attaches its agent cursor subscription once (not on every render).
const cursorSubscriptionRefs = new WeakMap<HostClient, (node: HTMLElement | null) => (() => void) | undefined>();
function cursorSubscriptionRef(client: HostClient): (node: HTMLElement | null) => (() => void) | undefined {
  let ref = cursorSubscriptionRefs.get(client);
  if (!ref) {
    ref = (node) => (node ? subscribeHostAgentCursors(client) : undefined);
    cursorSubscriptionRefs.set(client, ref);
  }
  return ref;
}
const EMPTY_RUNNING: Readonly<Record<string, TurnItem>> = {};
const noopSubscribe = () => () => {};

function useThreadActivity(client: HostClient | null, threadId: string) {
  const subscribe = client?.subscribe ?? noopSubscribe;
  const lines = useSyncExternalStore(subscribe, () => client?.getSnapshot().state.threads[threadId]?.lines ?? EMPTY_LINES);
  const running = useSyncExternalStore(subscribe, () => client?.getSnapshot().state.threads[threadId]?.running ?? EMPTY_RUNNING);
  const isRunning = useSyncExternalStore(subscribe, () => Boolean(client?.getSnapshot().state.cards[threadId]?.activeRunId));
  return { lines, running, isRunning };
}

/** Whether a screen operation ran on the surface `card` shows: the HUD's keystroke chip names only that surface's keys. */
function actedOn(row: StageActionRow, card: PreviewCard): boolean {
  const target = row.target;
  if (target === null) return false;
  // A phone cell's label is the device's name, then the app (host-written, e.g. "GOAT Dev iPhone · Settings").
  if (card.kind === "device") return target.kind === "phone" && (target.label === card.target || target.label.startsWith(card.target + " · "));
  if (card.kind === "desktop") return target.kind === "app" && target.label === card.target;
  if (card.kind !== "browser" || target.kind !== "tab") return false;
  if (target.tabId && card.tabId) return (extractRuntimeTabId(target.tabId) ?? target.tabId) === card.tabId;
  return normalizeBrowserDomain(target.label) === normalizeBrowserDomain(card.target);
}

/** The surface family a screen operation belongs to, for its verb ("Read" on a page, "Observed" on an app). */
function surfaceUseForMethod(method: string): SurfaceUseKind {
  if (method.startsWith("phone_")) return "phone";
  if (method.includes("tab") || method === "read_page") return "browser";
  return "computer";
}

function useStageCopy(): StageCopy {
  const t = useWebT();
  return {
    region: t("stageMode.region"),
    railLabel: t("stageMode.railLabel"),
    surfaces: t("stageMode.surfaces"),
    exit: t("stage.exit"),
    appLock: t("stageMode.appLock"),
    appLockOnHint: t("stageMode.appLockOnHint"),
    appLockOffHint: t("stageMode.appLockOffHint"),
    resume: t("previewSessions.resume"),
    stop: t("previewSessions.stop"),
    stopHint: t("previewSessions.stopEsc"),
    inControl: t("previewSessions.inControl"),
    yielding: t("stageMode.yielding"),
    bootedByYou: t("stageMode.bootedByYou"),
    yourDevice: t("stageMode.yourDevice"),
    physical: t("previewSessions.devicePhysical"),
    simulator: t("previewSessions.deviceSimulator"),
    empty: t("stageMode.empty"),
    plan: t("stageMode.plan"),
    planStatus: {
      pending: t("composerTasks.status.pending"),
      running: t("composerTasks.status.in_progress"),
      completed: t("composerTasks.status.completed"),
    },
    actions: t("stageMode.actions"),
    noActions: t("stageMode.noActions"),
    typing: t("screenCell.live.typing"),
    tileLeft: t("stageMode.tileLeft"),
    tileRight: t("stageMode.tileRight"),
    tileRestore: t("stageMode.tileRestore"),
    status: {
      working: t("previewSessions.working"),
      waiting: t("previewSessions.waiting"),
      paused: t("previewSessions.paused"),
      stopped: t("previewSessions.stopped"),
    },
    action: (row: StageActionRow) => {
      const use = surfaceUseForMethod(row.method);
      const key = surfaceActivityActionForToken(row.method, use) ?? surfaceActivityActionForToken(row.verb, use);
      return key ? t(surfaceActivityVerbKey(key, row.state === "running")) : row.verb;
    },
  };
}

const STAGE_ICONS: StageIcons = {
  stage: <PresentationIcon className="size-4" />,
  exit: <XIcon className="size-4" />,
  stop: <SquareIcon className="size-3 fill-current" />,
  resume: <RotateCcwIcon className="size-3.5" />,
  lock: <LockIcon className="size-3.5" />,
  desktop: <ComputerUseIcon className="size-4" />,
  browser: <BrowserUseIcon className="size-4" />,
  device: <PhoneUseIcon className="size-4" />,
};

/** The left column's header: the agent's plan (the thread's todo list) and its screen actions. */
export function StageModeRail({ threadId }: { readonly threadId: string }) {
  const client = useOptionalHostClient();
  const copy = useStageCopy();
  const { lines, running, isRunning } = useThreadActivity(client, threadId);
  const tasks = deriveComposerTasksPresentation(lines, running, isRunning);
  const plan: StagePlanStep[] = (tasks?.steps ?? []).map((step, index) => ({
    id: String(index),
    text: step.step,
    status: step.status === "inProgress" ? "running" : step.status,
  }));
  return <StageRail copy={copy} plan={plan} actions={stageActionRows(lines, running)} />;
}

type ActiveTilePreset = "split-left" | "split-right" | "focus-stage" | null;
let sharedTilePreset: ActiveTilePreset = null;
let hydratedTileBridge: unknown = null;
const tileListeners = new Set<() => void>();

function setSharedTilePreset(next: ActiveTilePreset) {
  if (sharedTilePreset === next) return;
  sharedTilePreset = next;
  for (const fn of tileListeners) fn();
}

function subscribeDesktopTiling(listener: () => void): () => void {
  tileListeners.add(listener);
  const bridge = typeof window !== "undefined" ? window.goat2Desktop : undefined;
  const getter = bridge?.getStageModeTilingState;
  if (getter && hydratedTileBridge !== bridge) {
    hydratedTileBridge = bridge;
    void getter()
      .then((res) => {
        if (typeof window === "undefined" || window.goat2Desktop !== bridge) return;
        setSharedTilePreset(res.active && res.preset && res.preset !== "restore" ? res.preset : null);
      })
      .catch(() => undefined);
  }
  return () => {
    tileListeners.delete(listener);
  };
}

function getDesktopTilingSnapshot(): ActiveTilePreset {
  return sharedTilePreset;
}

const stagePanelRef = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

/** The browser tab the thread's open right panel shows as the stage opens, read once (no subscription): the stage starts there. */
function readInitialStageBrowserTabId(threadId: string): string | null {
  const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, stagePanelRef(threadId));
  if (!panel.isOpen) return null;
  const active = panel.surfaces.find((surface) => surface.id === panel.activeSurfaceId);
  return active?.kind === "preview" && active.resourceId ? active.resourceId : null;
}

/** Leaving the stage on a browser tab shows that tab in the thread's right panel, when the panel is open and has it. */
function showStageTabInRightPanel(threadId: string, card: PreviewCard | null): void {
  if (card?.kind !== "browser" || !card.tabId) return;
  const ref = stagePanelRef(threadId);
  const store = useRightPanelStore.getState();
  const panel = selectThreadRightPanelState(store.byThreadKey, ref);
  const surfaceId = `browser:${card.tabId}`;
  if (!panel.isOpen || panel.activeSurfaceId === surfaceId || !panel.surfaces.some((surface) => surface.id === surfaceId)) return;
  store.activateSurface(ref, surfaceId);
}

async function applyDesktopTilePreset(preset: "split-left" | "split-right" | "focus-stage" | "restore"): Promise<boolean> {
  const desktopTile = typeof window !== "undefined" ? window.goat2Desktop?.setStageModeTiling : undefined;
  if (!desktopTile) return false;
  try {
    const res = await desktopTile(preset);
    if (res.applied) {
      setSharedTilePreset(res.active && res.preset && res.preset !== "restore" ? res.preset : null);
      return true;
    }
  } catch {
    // Ignore transient desktop IPC failure; tile indicator remains unchanged.
  }
  return false;
}

/** The right 62%: the thread's live surfaces with the Glow HUD, AppLock yield, Resume, Stop and Exit. */
export function StageModeSurface({ threadId }: { readonly threadId: string }) {
  const t = useWebT();
  const copy = useStageCopy();
  const { cards, stopped, client } = useComputerUseSessions();
  const { state: deviceState, refresh: refreshDevices } = useDeviceState(GOAT2_ENVIRONMENT_ID);
  const desktopHeld = useDesktopHolds((state) => state.held[threadId] === true);
  const explicitTakeovers = useExplicitTakeoverTabs();
  const setStage = usePreviewSessionStack((state) => state.setStage);
  const controls = usePreviewCardControls({ client, stopped, threadId, refreshDevices });
  const { lines, running } = useThreadActivity(client, threadId);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  // selectedId: the surface the person picked (a click or a yield), pinned until Resume. initialTabId: the right
  // panel's tab as the stage opened, preferred until the person picks a surface, resumes, or that tab stops.
  const [initialTabId, setInitialTabId] = useState(() => readInitialStageBrowserTabId(threadId));
  // The browser tab whose live-view lease this pane took (a granted yield): the only lease it ever hands back itself.
  const ownedLeaseRef = useRef<PreviewCard | null>(null);
  // Whether this pane is still mounted (set by the pane's own ref callback), for a yield the host grants late.
  const mountedRef = useRef(false);
  const leaseDepsRef = useLatestRef({
    client,
    onError: (error: unknown) => controls.reportError(t("previewSessions.resume"), error),
  });
  const [appLock, setAppLock] = useState(true);
  const tilePreset = useSyncExternalStore(subscribeDesktopTiling, getDesktopTilingSnapshot, () => null);
  const ownedTilingRef = useRef(false);
  const desktopTile = typeof window !== "undefined" ? window.goat2Desktop?.setStageModeTiling : undefined;
  const applyTile = (preset: "split-left" | "split-right" | "focus-stage" | "restore") => {
    if (!desktopTile) return;
    if (preset === "restore") {
      ownedTilingRef.current = false;
    } else {
      ownedTilingRef.current = true;
    }
    void applyDesktopTilePreset(preset);
  };
  // This stage's own pane: one thread can show in two panes, each with its own chosen surface.
  const paneKey = useId();

  const deviceCards = deviceSessionsToPreviewCards({
    state: deviceState,
    threadTitleById: (id) => client?.getSnapshot().state.cards[id]?.title ?? t("inbox.untitledThread"),
  });
  const stageCards: PreviewCard[] = [
    ...cards,
    ...deviceCards.filter((device) => !cards.some((card) => card.id === device.id)),
  ].filter((card) => card.threadId === threadId && card.kind !== "unresolved");
  const toSurface = (card: PreviewCard): StageSurface => {
    const yielded =
      (card.kind === "desktop" && ((!card.machine && stopped) || desktopHeld)) ||
      (card.kind === "browser" && card.status !== "stopped" && isBrowserCardTakenOver(card, explicitTakeovers)) ||
      (card.kind === "device" && card.status === "paused");
    const device =
      card.kind === "device" ? deviceState.devices.find((item) => item.hostId === card.deviceHostId && item.id === card.deviceId) : undefined;
    const deviceHost =
      card.kind === "device" && card.deviceHostId && card.deviceHostId !== "local"
        ? (deviceState.hosts.find((host) => host.id === card.deviceHostId)?.label ?? card.deviceHostId)
        : null;
    const place = card.machine ? card.machine.name.trim() || card.machine.nodeId : deviceHost;
    return {
      id: card.id,
      kind: card.kind === "desktop" || card.kind === "browser" ? card.kind : "device",
      title: shownCardTarget(card, t),
      status: yielded && card.status !== "stopped" ? "paused" : card.status,
      yielded,
      // A physical phone is co-driven: pausing it would also refuse the person's own touches (the physical-iOS stream
      // refuses input while paused), and the host already yields the agent on the person's touch (hub_human_input.rs,
      // physical_ios/stream_proxy.rs note_human_device_input). Everything else the stage holds with explicit Resume.
      yieldMode: card.kind === "device" && card.devicePhysical === true ? "codrive" : "hold",
      ...(card.kind === "device"
        ? {
            device: { platform: card.devicePlatform ?? "ios", physical: card.devicePhysical === true },
            ownership: stageDeviceOwnership(device, deviceState) ?? undefined,
          }
        : {}),
      ...(place ? { place } : {}),
    };
  };
  const baseSurfaces = stageCards.map(toSurface);
  const initialCard = initialTabId === null ? undefined : stageCards.find((card) => card.kind === "browser" && card.tabId === initialTabId);
  const otherActive = baseSurfaces.some(
    (surface) => surface.id !== initialCard?.id && (surface.status === "working" || surface.status === "waiting"),
  );
  const initialStopped = initialCard?.status === "stopped" && otherActive;
  if (initialStopped) setInitialTabId(null);
  const picked = pickStageSurface(
    baseSurfaces,
    selectedId ?? (initialCard && !initialStopped ? initialCard.id : null),
    selectedId !== null,
  );
  const selectedCard = picked ? stageCards.find((card) => card.id === picked.id) ?? null : null;
  const selectedBrowserLiveTabId = selectedCard?.kind === "browser" ? browserLiveTabId(selectedCard) : undefined;
  const liveTarget =
    selectedCard?.threadId && (selectedCard.kind === "desktop" || selectedCard.kind === "browser")
      ? {
          threadId: selectedCard.threadId,
          surface: selectedCard.kind,
          ...(selectedBrowserLiveTabId ? { tabId: selectedBrowserLiveTabId } : {}),
          ...(selectedCard.machine ? { machine: selectedCard.machine } : {}),
        }
      : null;
  // The person's live-view lease on the shown surface (the yield the host granted) counts as holding it.
  const liveControl = useLiveViewControl(client, liveTarget);
  const youHold = liveControl?.controller === "you" && selectedCard?.status !== "stopped";
  const surfaces = baseSurfaces.map((surface) =>
    youHold && surface.id === picked?.id ? { ...surface, yielded: true, status: "paused" as const } : surface,
  );
  // What the pane showed at its last commit, for a yield the host grants late and for the unmount hand-back.
  const stageViewRef = useLatestRef({
    pickedId: picked?.id ?? null,
    heldIds: surfaces.filter((surface) => surface.yielded).map((surface) => surface.id),
  });
  const [tilingUnmountRef] = useState(() => (node: HTMLElement | null) => {
    if (!node) return undefined;
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (ownedTilingRef.current) {
        ownedTilingRef.current = false;
        void applyDesktopTilePreset("restore");
      }
      const owned = ownedLeaseRef.current;
      ownedLeaseRef.current = null;
      if (owned && stageViewRef.current.heldIds.includes(owned.id)) {
        cuaReleaseBrowserLease(owned, leaseDepsRef.current.client, leaseDepsRef.current.onError);
      }
    };
  });
  const cursorThread = selectedCard?.threadId ?? threadId;
  const desktopCursor = useDesktopAgentCursor(cursorThread, selectedCard?.kind === "desktop" ? (selectedCard.runId ?? "") : "");
  const tabCursor = useAgentCursorForTab(
    cursorThread,
    selectedCard?.kind === "browser" ? (selectedCard.tabId ?? null) : null,
    selectedCard?.kind === "browser" ? runtimeTabIdForCard(selectedCard) : null,
  );
  const cursor = selectedCard?.kind === "desktop" ? desktopCursor.snapshot : selectedCard?.kind === "browser" ? tabCursor.snapshot : null;
  const hud: StageHudState = {
    point: cursor?.point ?? null,
    phase: cursor?.phase ?? (selectedCard?.status === "working" ? "resting" : null),
    needsYou: cursor?.needsYou === true || selectedCard?.status === "waiting",
    keystroke: selectedCard ? stageKeystroke(stageActionRows(lines, running).filter((row) => actedOn(row, selectedCard))) : null,
  };
  const cardFor = (surface: StageSurface) => stageCards.find((card) => card.id === surface.id) ?? null;
  const desktopCount = stageCards.filter((card) => card.kind === "desktop" && card.status !== "stopped").length;
  const reportYieldError = (error: unknown) => controls.reportError(t("handoff.action.takeOver"), error);
  const reportResumeError = (error: unknown) => controls.reportError(t("previewSessions.resume"), error);
  /**
   * Hands back this pane's own browser lease, unless it is on `keepId` (the surface the person stays on). A lease the
   * host already took back (its surface no longer reads as held) is only forgotten: there is nothing to release.
   */
  const releaseOwnedLease = (keepId?: string) => {
    const owned = ownedLeaseRef.current;
    if (!owned || owned.id === keepId) return;
    ownedLeaseRef.current = null;
    if (surfaces.find((surface) => surface.id === owned.id)?.yielded === true) {
      cuaReleaseBrowserLease(owned, client, reportResumeError);
    }
  };
  // Esc stops the shown surface while the agent drives it, as its Stop button does, and only while focus is in this
  // stage's own pane: bare Escape anywhere else never stops computer use (#4688). While the person holds the surface,
  // or uses a co-driven phone, Escape typed into it is theirs (the app's Escape, the phone stream's own release);
  // elsewhere in the pane it stops a co-driven phone and does nothing on a held surface.
  const shown = surfaces.find((surface) => surface.id === picked?.id);
  const shownHeld = shown?.yielded === true;
  const personOwnsKeys = shownHeld || shown?.yieldMode === "codrive";
  useEscapeLayer({
    tier: "overlayPanel",
    enabled: selectedCard !== null && selectedCard.status !== "stopped",
    claims: (event) => {
      if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return false;
      if (!(event.target instanceof Element) || escapeOwnedAbove(event.target)) return false;
      if (event.target.closest("[data-stage-surface-pane]")?.getAttribute("data-stage-pane-key") !== paneKey) return false;
      return !(personOwnsKeys && event.target.closest("[data-stage-picture]") !== null);
    },
    onEscape: () => {
      if (selectedCard && !shownHeld) controls.stop(selectedCard);
    },
  });
  return (
    <div ref={tilingUnmountRef} style={{ display: "contents" }}>
      <StageViewport
        paneKey={paneKey}
        copy={copy}
        icons={STAGE_ICONS}
        surfaces={surfaces}
        selectedId={picked?.id ?? null}
        onSelect={(id) => {
          releaseOwnedLease(id);
          setInitialTabId(null);
          setSelectedId(id);
        }}
        hud={hud}
        appLock={appLock}
        onAppLockChange={setAppLock}
        paneRef={client ? cursorSubscriptionRef(client) : undefined}
      tiling={desktopTile ? { activePreset: tilePreset, onTile: applyTile } : undefined}
      renderPicture={(surface) => {
        const card = cardFor(surface);
        if (!card) return null;
        // A phone or simulator shows its interactive stream (the Device tab's own view, one live view per device), so
        // the person's input reaches it once the agent paused; Escape stays the stage's stop there.
        if (card.kind === "device" && card.deviceId) {
          const device = deviceState.devices.find((item) => item.hostId === card.deviceHostId && item.id === card.deviceId);
          const cursorThreadId = card.threadId
            ? card.machine && !threadKeyParts(card.threadId)
              ? threadKey(card.threadId, card.machine)
              : card.threadId
            : undefined;
          return (
            <DeviceLiveView
              environmentId={GOAT2_ENVIRONMENT_ID}
              threadId={cursorThreadId}
              humanInput={card.status === "paused"}
              platform={card.devicePlatform ?? "ios"}
              deviceId={card.deviceId}
              deviceName={device?.name ?? card.target}
              physical={card.devicePhysical === true}
              hostId={card.deviceHostId ?? "local"}
              visible
              allowPhoneView
              escapeLayer={false}
            />
          );
        }
        return (
          <TimelineThreadContext.Provider value={card.threadId ?? null}>
            <PreviewSessionPicture
              card={card}
              stopped={stopped && !card.machine}
              agentCursor={(card.kind === "desktop" || card.kind === "browser") && card.threadId !== undefined}
              allowUnscopedCursor={desktopCount <= 1}
              interactiveLiveView={appLock}
              liveControlToggle={false}
            />
          </TimelineThreadContext.Provider>
        );
      }}
      onYield={(surface) => {
        releaseOwnedLease(surface.id);
        setSelectedId(surface.id);
        const card = cardFor(surface);
        if (!card) return Promise.resolve(false);
        return cuaYield(card, client, reportYieldError).then((granted) => {
          if (!granted || card.kind !== "browser") return granted;
          // Granted after the pane closed or the person moved to another surface: hand it straight back.
          if (!mountedRef.current || stageViewRef.current.pickedId !== card.id) {
            cuaReleaseBrowserLease(card, leaseDepsRef.current.client, leaseDepsRef.current.onError);
          } else {
            ownedLeaseRef.current = card;
          }
          return granted;
        });
      }}
      onResume={(surface) => {
        const card = cardFor(surface);
        if (!card) return;
        if (ownedLeaseRef.current?.id === card.id) ownedLeaseRef.current = null;
        cuaReleaseBrowserLease(card, client, reportResumeError);
        controls.resume(card);
        // Follow the agent again: the stage shows whatever surface it works on next.
        setSelectedId(null);
        setInitialTabId(null);
      }}
      onStop={(surface) => {
        const card = cardFor(surface);
        if (card) controls.stop(card);
      }}
      onExit={() => {
        if (ownedTilingRef.current) {
          ownedTilingRef.current = false;
          void applyDesktopTilePreset("restore");
        }
        releaseOwnedLease();
        showStageTabInRightPanel(threadId, selectedCard);
        setStage(threadId, false);
      }}
      />
    </div>
  );
}

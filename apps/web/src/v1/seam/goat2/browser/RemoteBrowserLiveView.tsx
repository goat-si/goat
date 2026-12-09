// Part 6A: a Browser tab of a thread on another machine. That machine's browser holds the page, so this window
// cannot attach a local <webview>; it shows the machine's live browser frames instead (subscribe_preview_frames with
// surface "browser" and the thread's machine; the connected host relays ui_remote_panels.browser_preview/1, latest
// only, and fails closed). Every state without a picture says why.
//
// Track 6A-3: a web window without the desktop preview bridge (hosted web over WS) cannot attach a <webview> for the
// host's own threads either, so it shows the host's live browser frames the same way, with no machine (no relay
// needed). The view is read-only and the frames are the host's redacted, fail-closed browser frames. The engine pill
// names the engine and EngineChoice the thread's latest screen_run cell on this tab recorded.
import type { ScopedThreadRef } from "@goat/contracts";
import { scopedThreadKey } from "@goat/client-runtime/environment";
import type { MachineRef, PreviewFrameEvent } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";

import { useOptionalHostClient } from "../../../../host/HostProvider";
import type { HostClient } from "../../../../host/client.ts";
import { findThreadCard } from "../../../../host/threadIdentity.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index";
import { readGoat2PreviewBridge } from "../../components/preview/previewBridge";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { useDocumentVisible, useHostConnectionEpoch, useLiveDesktopFrame } from "../preview-sessions/livePictureSource";
import { BrowserEnginePill } from "./BrowserEnginePill";
import { latestBrowserEngineForTab } from "./browserEngineChoice";
import { useLocalMachineName } from "./localMachineName";
import { latestThreadBrowserEngine } from "./ThreadBrowserEnginePill";
import { remoteBrowserTabLabelKey, useRemoteBrowserTabLabels } from "./remoteBrowserTabs";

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
type NoPictureState =
  | "relay-off"
  | "offline"
  | "connecting"
  | "unsupported"
  | "waiting"
  | "closed"
  | "private"
  | "paused"
  | "stopped"
  | "capture-failed";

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

function noPictureState(event: Exclude<PreviewFrameEvent, LiveFrame>): NoPictureState {
  switch (event.reason) {
    case "unsupported":
      return "unsupported";
    case "windowUnknown":
      return "waiting";
    case "windowGone":
      return "closed";
    case "private":
      return "private";
    case "paused":
      return "paused";
    case "stopped":
      return "stopped";
    default:
      return "capture-failed";
  }
}

interface RemoteBrowserLiveViewProps {
  readonly threadRef: ScopedThreadRef;
  /** The tab id on the thread's machine; null watches the thread's active tab there. */
  readonly tabId: string | null;
  /** True while the right panel is open with this tab active. */
  readonly visible: boolean;
  readonly thread: BrowserLiveThread;
}

export function RemoteBrowserLiveView({ threadRef, tabId, visible, thread }: RemoteBrowserLiveViewProps) {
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
  const label = useRemoteBrowserTabLabels((state) =>
    tabId ? state.byTab[remoteBrowserTabLabelKey(scopedThreadKey(threadRef), tabId)] : undefined,
  );
  const lines = usePanelThreadLines(client, threadRef.threadId);
  // Cheap: the per-call engine map is cached per log lines array (browserEngineChoice.ts).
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
            ? noPictureState(event as Exclude<PreviewFrameEvent, LiveFrame>)
            : "connecting";

  return (
    <div
      className="flex min-h-0 flex-1 flex-col bg-background"
      data-goat2-remote-browser-tab={isRemote ? (tabId ?? "active") : undefined}
      data-goat2-host-browser-tab={isRemote ? undefined : (tabId ?? "active")}
      data-remote-browser-state={state}
    >
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-border px-3 text-xs text-muted-foreground">
        <BrowserEnginePill
          engine={engineInfo?.engine ?? "builtin"}
          choice={engineInfo?.choice ?? null}
          device={machineName}
          isRemote={isRemote}
        />
        <span className="min-w-0 flex-1 truncate">
          {label ? <span className="font-medium text-foreground">{label}</span> : null}
          {label ? " · " : null}
          {t("browser.remote.title", { machine: machineName })}
        </span>
        {state === "live" ? (
          <span className="shrink-0 font-medium text-foreground">
            {t("browser.remote.live")}
          </span>
        ) : null}
      </div>
      <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden bg-muted/30">
        {frame ? (
          <img
            data-remote-browser-frame=""
            src={"data:" + frame.mime + ";base64," + frame.data}
            width={frame.width}
            height={frame.height}
            alt={t("browser.remote.frameAlt", { machine: machineName })}
            draggable={false}
            className="max-h-full max-w-full select-none object-contain"
          />
        ) : (
          <p role="status" className="max-w-sm px-6 text-center text-sm leading-relaxed text-muted-foreground">
            {t(MESSAGE[state as NoPictureState], { machine: machineName })}
          </p>
        )}
      </div>
    </div>
  );
}


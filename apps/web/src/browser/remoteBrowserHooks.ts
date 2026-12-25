// External-store hooks and thread-identity types extracted from RemoteBrowserLiveView.tsx
// so every browser live-view module stays strictly <= 600 lines.
import type { ScopedThreadRef } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";

import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { useOptionalHostClient } from "../host/HostProvider";
import type { HostClient } from "../host/client.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import type { LogLine } from "../host/wire.ts";
import { readGoat2PreviewBridge } from "../components/preview/previewBridge";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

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
    client && panelThread ? cardsSubscribeOf(client) : noopSubscribe,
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
    client && panelThread ? cardsSubscribeOf(client) : noopSubscribe,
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
export function usePanelThreadLines(client: HostClient | null, panelThreadKey: string): ReadonlyArray<LogLine> {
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
export function useHostRelaysRemotePreview(client: HostClient | null): boolean | null {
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

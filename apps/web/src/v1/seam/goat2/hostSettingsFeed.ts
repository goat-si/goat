// Shared HostClient.watchSettings + connection/refusal/reconnect feed state machine for GOAT 2 settings hooks
// (generalSettingsHost.ts, skillsMcpHost.ts).
import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import type { HostSettings } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";

export type HostSettingsFeedStatus = "loading" | "live" | "unavailable";

export function initialStatusForClient(client: HostClient | null): HostSettingsFeedStatus {
  if (!client) return "unavailable";
  const snap = client.getSnapshot();
  if (snap.connection === "closed") return "unavailable";
  if (snap.connection === "connecting" && snap.everConnected) return "unavailable";
  return "loading";
}

export interface UseHostSettingsFeedOptions {
  /** Runs when the mounted HostClient instance changes (before subscribing to the new client). */
  readonly onReset?: (client: HostClient | null) => void;
  /** Runs whenever a live host settings frame arrives while open. */
  readonly onLiveFrame?: (settings: HostSettings, client: HostClient) => void;
  /** Runs when the host explicitly refuses subscribe_settings asynchronously. */
  readonly onRefused?: () => void;
}

export interface HostSettingsFeedState {
  readonly client: HostClient | null;
  readonly liveSettings: HostSettings | null;
  readonly setLiveSettings: Dispatch<SetStateAction<HostSettings | null>>;
  readonly status: HostSettingsFeedStatus;
}

/** Subscribes to HostClient connection state and watchSettings, handling reconnects, stale replays, and refusals. */
export function useHostSettingsFeed(options?: UseHostSettingsFeedOptions): HostSettingsFeedState {
  const client = useOptionalHostClient();
  const [liveSettings, setLiveSettings] = useState<HostSettings | null>(null);
  const [status, setStatus] = useState<HostSettingsFeedStatus>(() => initialStatusForClient(client));
  const callbacksRef = useRef(options);
  callbacksRef.current = options;

  useEffect(() => {
    callbacksRef.current?.onReset?.(client);
    if (!client) {
      setLiveSettings(null);
      setStatus("unavailable");
      return;
    }

    let active = true;
    let refused = false;
    let latest: HostSettings | null = null;
    let inWatchInit = true;

    const syncStatus = () => {
      if (!active) return;
      const snap = client.getSnapshot();
      if (snap.connection !== "open") {
        // Leaving "open" invalidates any previous refusal or cached snapshot so a subsequent reopen
        // always transitions cleanly through "loading" until the fresh subscribe_settings answers.
        refused = false;
        latest = null;
        if (snap.connection === "closed") {
          setStatus("unavailable");
        } else {
          setStatus(snap.everConnected ? "unavailable" : "loading");
        }
        return;
      }
      if (refused) {
        setStatus("unavailable");
        return;
      }
      setStatus(latest !== null ? "live" : "loading");
    };

    const stopWatch = client.watchSettings((next) => {
      if (!active) return;
      if (next !== null) {
        if (inWatchInit && client.getSnapshot().connection !== "open") {
          // Ignore stale cached replay when mounting while disconnected/connecting;
          // a fresh settings frame will arrive once the socket opens.
          latest = null;
        } else {
          refused = false;
          latest = next;
          setLiveSettings(next);
          callbacksRef.current?.onLiveFrame?.(next, client);
        }
      } else if (!inWatchInit) {
        // An asynchronous null from watchSettings signals an explicit host refusal (subscribe_settings error frame),
        // even on a reconnect after previously being live or before rAF delivers the "open" notification.
        refused = true;
        latest = null;
        setLiveSettings(null);
        callbacksRef.current?.onRefused?.();
      }
      syncStatus();
    });
    inWatchInit = false;

    const stopConn = client.subscribe(syncStatus);
    syncStatus();

    return () => {
      active = false;
      stopConn();
      stopWatch();
    };
  }, [client]);

  return { client, liveSettings, setLiveSettings, status };
}

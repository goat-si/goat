import { useEffect, useState } from "react";
import type { ConnectionState } from "../host/transport.ts";

export type SidebarSyncStatus = "updating" | "disconnected" | null;

export interface SidebarSyncStatusInput {
  readonly connection: ConnectionState;
  readonly localCardsCaughtUp: boolean;
  readonly fromCache: boolean;
}

/**
 * Grace window before surfacing the quiet "Updating" footer at the bottom of
 * the thread sidebar. Suppresses transient local catch-up/reconnect flashes
 * while still showing sustained sync stalls.
 */
export const SIDEBAR_UPDATING_GRACE_MS = 800;

/**
 * Resolves raw sidebar sync status from local host connectivity alone.
 * Remote machine replays (`machinesReplaying`) are intentionally excluded so
 * peer reconnects never flicker a global sidebar indicator.
 */
export function resolveRawSidebarSyncStatus({
  connection,
  localCardsCaughtUp,
  fromCache,
}: SidebarSyncStatusInput): SidebarSyncStatus {
  if (localCardsCaughtUp && !fromCache) return null;
  return connection === "closed" ? "disconnected" : "updating";
}

export function useSidebarSyncStatus(input: SidebarSyncStatusInput): SidebarSyncStatus {
  const raw = resolveRawSidebarSyncStatus(input);
  const [updatingReady, setUpdatingReady] = useState(false);
  const [prevRaw, setPrevRaw] = useState<SidebarSyncStatus>(raw);
  if (prevRaw !== raw) {
    setPrevRaw(raw);
    if (updatingReady) setUpdatingReady(false);
  }

  // ratchet-allow react-effect-hooks -- bounded grace-window timer delaying transient local sync status
  useEffect(() => {
    if (raw !== "updating") return;
    const timer = setTimeout(() => {
      setUpdatingReady(true);
    }, SIDEBAR_UPDATING_GRACE_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [raw]);

  if (raw === "disconnected") return "disconnected";
  if (raw === "updating") return updatingReady ? "updating" : null;
  return null;
}

// GOAT 2 seam: host-backed storage cleanup feed and manual runner for Settings › Storage.
// Worktree rule edits (updateStorageCleanupSettings) are owned solely by P5-U2's WorktreeSettingsSection.
// Uses ONLY existing HostClient feeds/commands: watchSettings (for rule-enablement gating on Delete now),
// watchStorageCleanup, and run_storage_cleanup (crates/goat2-contracts/src/storage_cleanup.rs).
import { useEffect, useRef, useState } from "react";
import type {
  StorageCleanupReport,
  StorageCleanupSettings as HostStorageCleanupSettings,
} from "@goat2/contracts-rs";
import type { HostClient, StorageCleanupFeed } from "../../../host/client.ts";
import { useHostSettingsFeed, type HostSettingsFeedStatus } from "./hostSettingsFeed.ts";

const NO_CLEANUP_FEED: StorageCleanupFeed = { ready: false, report: null, run: null };

/** Matches GOAT 1 StorageSettings.tsx:340-347 rule-enablement check for the Delete now button. */
export function hasActiveWorktreeCleanupRules(settings: HostStorageCleanupSettings): boolean {
  return (
    settings.worktreeAfterDays !== null ||
    settings.worktreeKeepRecent !== null ||
    settings.worktreeOnArchive ||
    settings.worktreeSettledAfterDays !== null ||
    settings.worktreeOnMerge ||
    settings.worktreeOnDelete ||
    settings.worktreeUnchanged
  );
}

export type RunStorageCleanupOutcome =
  | { readonly ok: true; readonly report: StorageCleanupReport | null }
  | {
      readonly ok: false;
      readonly notAvailable: boolean;
      readonly ignored?: boolean;
      readonly error: string;
    };

export interface HostStorageSettingsState {
  readonly status: HostSettingsFeedStatus;
  readonly unavailableReason: string | null;
  readonly isRemoteScope: boolean;
  readonly targetLabel: string;
  readonly hasRules: boolean;
  readonly cleanupFeed: StorageCleanupFeed;
  readonly runUnavailable: boolean;
  readonly runPending: boolean;
  readonly runCleanup: () => Promise<RunStorageCleanupOutcome>;
}

/** Subscribes to HostClient settings + storage cleanup feeds and exposes the manual cleanup trigger. */
export function useHostStorageSettings(): HostStorageSettingsState {
  const [cleanupFeed, setCleanupFeed] = useState<StorageCleanupFeed>(NO_CLEANUP_FEED);
  const [runUnavailable, setRunUnavailable] = useState(false);
  const [runPending, setRunPending] = useState(false);
  const runInFlightRef = useRef(false);

  const { client, liveSettings, status, unavailableReason, isRemoteScope, targetLabel } =
    useHostSettingsFeed({
      onReset: () => {
        runInFlightRef.current = false;
        setRunUnavailable(false);
        setRunPending(false);
      },
    });

  const mountedClientRef = useRef<HostClient | null>(client);
  mountedClientRef.current = client;

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to HostClient's C5-37 storage cleanup feed
  useEffect(() => {
    mountedClientRef.current = client;
    if (!client) {
      setCleanupFeed(NO_CLEANUP_FEED);
      setRunUnavailable(false);
      return () => {
        mountedClientRef.current = null;
      };
    }
    setRunUnavailable(false);
    const unwatch = client.watchStorageCleanup((next) => {
      setCleanupFeed(next);
      if (!next.ready) setRunUnavailable(false);
    });
    return () => {
      mountedClientRef.current = null;
      unwatch();
    };
  }, [client]);

  const runCleanup = async (): Promise<RunStorageCleanupOutcome> => {
    if (!client) {
      return { ok: false, notAvailable: false, error: "Not connected to the GOAT host." };
    }
    if (runInFlightRef.current) {
      return { ok: false, notAvailable: false, ignored: true, error: "" };
    }
    runInFlightRef.current = true;
    setRunPending(true);
    try {
      // Answered after the run (its report or error): at once plus the cleanup feed on a host with background answers,
      // or a request kept pending while connected on an older host, so Delete now stays on Deleting… until it ends.
      const result = await client.runStorageCleanup();
      if (mountedClientRef.current !== client) {
        return { ok: false, notAvailable: false, ignored: true, error: "" };
      }
      if (!result.ok) {
        const notAvailable = result.error?.reason === "not_available";
        if (notAvailable) setRunUnavailable(true);
        return {
          ok: false,
          notAvailable,
          error: result.error?.message || "Could not run storage cleanup.",
        };
      }
      const report = result.value?.storageCleanupReport ?? null;
      if (report !== null) {
        setCleanupFeed((prev) => ({ ...prev, ready: true, report }));
      }
      return { ok: true, report };
    } catch (err) {
      if (mountedClientRef.current !== client) {
        return { ok: false, notAvailable: false, ignored: true, error: "" };
      }
      return {
        ok: false,
        notAvailable: false,
        error: err instanceof Error && err.message ? err.message : "Could not run storage cleanup.",
      };
    } finally {
      if (mountedClientRef.current === client) {
        runInFlightRef.current = false;
        setRunPending(false);
      }
    }
  };

  return {
    status,
    unavailableReason,
    isRemoteScope,
    targetLabel,
    hasRules: liveSettings !== null && hasActiveWorktreeCleanupRules(liveSettings.storageCleanup),
    cleanupFeed,
    runUnavailable,
    // A run started anywhere (another window, a confirm, the schedule) shows as Deleting… too, and offers no second one.
    runPending: runPending || cleanupFeed.run?.state === "running",
    runCleanup,
  };
}

// GOAT 2 seam: host-backed storage cleanup feed and manual runner for Settings › Storage.
// Worktree rule edits (updateStorageCleanupSettings) are owned solely by P5-U2's WorktreeSettingsSection.
// Uses ONLY existing HostClient feeds/commands: watchSettings (for rule-enablement gating on Delete now),
// watchStorageCleanup, and run_storage_cleanup (crates/goat2-contracts/src/storage_cleanup.rs).
import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { useLatestRef } from "./lib/useLatest.ts";
import type {
  HostDiskPressure,
  MachineRef,
  StorageCleanupReport,
  StorageCleanupSettings as HostStorageCleanupSettings,
} from "@goat2/contracts-rs";
import type { FleetFeed, StorageCleanupFeed } from "@goat2/client";
import type { HostClient } from "./host/client.ts";
import { useHostSettingsFeed, type HostSettingsFeedStatus } from "./hostSettingsFeed.ts";
import "./i18n/groups/providerSetup.ts";
import { webT } from "./i18n/index.ts";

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
  /** The remote machine whose storage this page shows (null on this machine). */
  readonly remoteMachine: MachineRef | null;
  /** Why another machine's cleanup feed is not live (refused, outdated, unreachable); null otherwise. */
  readonly remoteRefusal: string | null;
  /** Another machine's free disk space from the fleet feed; null when it reports none (or on this machine). */
  readonly remoteDisk: HostDiskPressure | null;
}

/** The selected machine's disk reading in a fleet snapshot (the home host relays every machine's sample). */
export function fleetDisk(feed: FleetFeed | null, nodeId: string): HostDiskPressure | null {
  const row = feed?.snapshot?.machines.find((machine) => machine.status.machine.nodeId === nodeId);
  return row?.sample?.disk ?? null;
}

interface RunCleanupContext {
  readonly client: HostClient | null;
  readonly runInFlightRef: { current: boolean };
  readonly generationRef: { readonly current: number };
  readonly remoteMachineRef: { readonly current: MachineRef | null };
  readonly mountedClientRef: { readonly current: HostClient | null };
  readonly setRunPending: Dispatch<SetStateAction<boolean>>;
  readonly setRunUnavailable: Dispatch<SetStateAction<boolean>>;
  readonly setCleanupFeed: Dispatch<SetStateAction<StorageCleanupFeed>>;
}

// Outside the hook: React Compiler does not compile try/finally.
async function runStorageCleanup(
  { client, runInFlightRef, generationRef, remoteMachineRef, mountedClientRef, setRunPending, setRunUnavailable, setCleanupFeed }: RunCleanupContext,
): Promise<RunStorageCleanupOutcome> {
  if (!client) {
    return { ok: false, notAvailable: false, error: webT("appError.notConnected") };
  }
  if (runInFlightRef.current) {
    return { ok: false, notAvailable: false, ignored: true, error: "" };
  }
  const generation = generationRef.current;
  runInFlightRef.current = true;
  setRunPending(true);
  try {
    // Answered after the run (its report or error): at once plus the cleanup feed on a host with background answers,
    // or a request kept pending while connected on an older host, so Delete now stays on Deleting… until it ends.
    const machine = remoteMachineRef.current;
    const result = await client.runStorageCleanup(machine ?? undefined);
    if (mountedClientRef.current !== client || generationRef.current !== generation) {
      return { ok: false, notAvailable: false, ignored: true, error: "" };
    }
    if (!result.ok) {
      const notAvailable = result.error?.reason === "not_available";
      if (notAvailable) setRunUnavailable(true);
      return {
        ok: false,
        notAvailable,
        error: result.error?.message || webT("providerSetup.cleanupFailed"),
      };
    }
    const report = result.value?.storageCleanupReport ?? null;
    if (report !== null) {
      setCleanupFeed((prev) => ({ ...prev, ready: true, report }));
    }
    return { ok: true, report };
  } catch (err) {
    if (mountedClientRef.current !== client || generationRef.current !== generation) {
      return { ok: false, notAvailable: false, ignored: true, error: "" };
    }
    return {
      ok: false,
      notAvailable: false,
      error: err instanceof Error && err.message ? err.message : webT("providerSetup.cleanupFailed"),
    };
  } finally {
    if (mountedClientRef.current === client && generationRef.current === generation) {
      runInFlightRef.current = false;
      setRunPending(false);
    }
  }

}

/** Subscribes to HostClient settings + storage cleanup feeds and exposes the manual cleanup trigger. */
export function useHostStorageSettings(): HostStorageSettingsState {
  const [cleanupFeed, setCleanupFeed] = useState<StorageCleanupFeed>(NO_CLEANUP_FEED);
  const [runUnavailable, setRunUnavailable] = useState(false);
  const [runPending, setRunPending] = useState(false);
  const runInFlightRef = useRef(false);
  const [remoteRefusal, setRemoteRefusal] = useState<string | null>(null);
  const [remoteDisk, setRemoteDisk] = useState<HostDiskPressure | null>(null);

  const { client, liveSettings, status, unavailableReason, isRemoteScope, targetLabel, remoteMachine: scopeMachine } =
    useHostSettingsFeed({
      onReset: () => {
        runInFlightRef.current = false;
        setRunUnavailable(false);
        setRunPending(false);
      },
    });

  // Every effect and request is keyed by the machine: an answer for a machine the page no longer shows is dropped.
  const remoteMachine = isRemoteScope ? scopeMachine : null;
  const machineKey = remoteMachine?.nodeId ?? null;
  const remoteMachineRef = useLatestRef<MachineRef | null>(remoteMachine);
  const mountedClientRef = useLatestRef<HostClient | null>(client);
  // Bumped on every client or machine change (A -> B -> A included): a request answers only the scope it started in.
  const generationRef = useRef(0);

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to HostClient's C5-37 storage cleanup feed
  useEffect(() => {
    mountedClientRef.current = client;
    generationRef.current += 1;
    setCleanupFeed(NO_CLEANUP_FEED);
    setRemoteRefusal(null);
    setRemoteDisk(null);
    runInFlightRef.current = false;
    setRunPending(false);
    setRunUnavailable(false);
    if (!client) {
      return () => {
        mountedClientRef.current = null;
      };
    }
    const machine = remoteMachineRef.current;
    if (machine) {
      const unwatch = client.watchMachineStorageCleanup(machine, (next) => {
        setCleanupFeed({ ready: next.ready, report: next.report, run: next.run });
        setRemoteRefusal(next.refusal);
      });
      const unwatchFleet = client.watchFleet((feed) => setRemoteDisk(fleetDisk(feed, machine.nodeId)));
      return () => {
        mountedClientRef.current = null;
        unwatch();
        unwatchFleet();
      };
    }
    const unwatch = client.watchStorageCleanup((next) => {
      setCleanupFeed(next);
      if (!next.ready) setRunUnavailable(false);
    });
    return () => {
      mountedClientRef.current = null;
      unwatch();
    };
  }, [client, machineKey]);

  const runCleanup = () =>
    runStorageCleanup({ client, runInFlightRef, generationRef, remoteMachineRef, mountedClientRef, setRunPending, setRunUnavailable, setCleanupFeed });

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
    remoteMachine,
    remoteRefusal,
    remoteDisk,
  };
}

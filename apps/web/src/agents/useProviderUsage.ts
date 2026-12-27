import { useState, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { ProviderWireUsage } from "@goat2/contracts-rs";
import { useProviderEntries, useProviderFeed } from "../providers/context.tsx";
import type { Selection } from "../providers/ModelChip.tsx";
import { useFleetUsageFeed } from "../usage/useFleetUsageFeed.ts";
import { selectUsage } from "./usageSelection.ts";

/** Minimum interval between focus/visibilitychange refreshes so paired alt-tab events coalesce into one render. */
export const USAGE_FOCUS_COALESCE_MS = 100;

/** setTimeout's largest delay; a later reset is re-armed when the window next takes focus. */
const MAX_TIMER_DELAY_MS = 2147483647;

/**
 * The time a usage reading is judged against, as an external store: it moves when the window takes focus or becomes
 * visible again (coalesced) and just after the reading's reset, and never on its own render, so the reading is
 * recomputed only then and React Compiler can cache it on this value.
 */
function createUsageClock() {
  // A new object per refresh: a refresh within the same millisecond still re-renders, as a focus refresh always did.
  let reading = { now: Date.now() };
  let lastFocusRefreshAt = -Infinity;
  return {
    read: () => reading,
    subscribe: (resetsAt: string | null, onChange: () => void) => {
      const refresh = () => {
        reading = { now: Date.now() };
        onChange();
      };
      const onFocusOrVisible = () => {
        const at = Date.now();
        if (at - lastFocusRefreshAt < USAGE_FOCUS_COALESCE_MS) return;
        lastFocusRefreshAt = at;
        refresh();
      };
      const onVisibilityChange = () => {
        if (document.visibilityState === "hidden") return;
        onFocusOrVisible();
      };
      const resetAt = resetsAt === null ? Number.NaN : Date.parse(resetsAt);
      const delay = resetAt - Date.now();
      // A reading whose reset passed after the clock last moved is judged against the time now, once.
      if (delay <= 0 && resetAt > reading.now) refresh();
      const timer = delay > 0 ? window.setTimeout(refresh, Math.min(delay + 1, MAX_TIMER_DELAY_MS)) : undefined;
      window.addEventListener("focus", onFocusOrVisible);
      document.addEventListener("visibilitychange", onVisibilityChange);
      return () => {
        if (timer !== undefined) window.clearTimeout(timer);
        window.removeEventListener("focus", onFocusOrVisible);
        document.removeEventListener("visibilitychange", onVisibilityChange);
      };
    },
  };
}

interface ScopedUsageSource {
  readonly source: ProviderWireUsage | undefined;
  readonly driver: string | undefined;
  readonly unavailable: boolean;
  readonly feedStale: boolean;
}

/**
 * The selection's usage reading, strictly scoped to `(machine, selection.instanceId)`. Its own hook: a hook's result
 * is frozen, so the reading computed from it after the clock below is cached on its inputs (inline, React Compiler
 * could not cache it across the clock's hooks and every render of a thread column built a new reading, which
 * re-rendered its status banners on each streamed delta).
 */
function useUsageSource(selection: Selection | null, machine: MachineRef | null): ScopedUsageSource {
  const entries = useProviderEntries();
  const localFeed = useProviderFeed();
  const fleetUsage = useFleetUsageFeed(machine != null);

  if (machine != null) {
    // Remote Pen 2 peer thread/bot: NEVER read local providerEntries or local feed status.
    const unavailable = fleetUsage.refusal !== null || fleetUsage.supported === false;
    const machineRow = fleetUsage.machines.find((row) => row.machine.nodeId === machine.nodeId);
    const reading =
      selection && !unavailable
        ? machineRow?.providers.find((provider) => provider.instanceId === selection.instanceId)
        : undefined;
    const source =
      reading && reading.usage.providerInstanceId === selection?.instanceId ? reading.usage : undefined;
    const feedStale = !fleetUsage.live || machineRow?.state !== "online";
    return { source, driver: reading?.driver, unavailable, feedStale };
  }

  const entry = selection ? entries?.find((item) => item.instanceId === selection.instanceId) : undefined;
  const source =
    entry && entry.usage?.providerInstanceId === selection?.instanceId ? entry.usage : undefined;
  return {
    source,
    driver: entry?.driver,
    unavailable: localFeed?.status === "refused",
    feedStale: localFeed?.status !== "live",
  };
}

export function useProviderUsage(selection: Selection | null, machine: MachineRef | null = null) {
  const { source, driver, unavailable, feedStale } = useUsageSource(selection, machine);
  const model = selection?.model ?? "";
  // The reset time does not depend on the clock; only whether it has passed does.
  const resetsAt = selectUsage(source, model, 0, driver).resetsAt;
  const [clock] = useState(createUsageClock);
  const { now } = useSyncExternalStore((onChange) => clock.subscribe(resetsAt, onChange), clock.read, clock.read);
  const result = selectUsage(source, model, now, driver);
  if (unavailable) return { ...result, state: "unavailable" as const };
  return { ...result, stale: result.stale || feedStale };
}

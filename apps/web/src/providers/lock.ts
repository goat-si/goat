// Provider lock and deferred cross-provider switching rules for coding threads and bots.
// Once a coding thread has started (session, active/finished run, or answer), its driver is locked unless the host
// advertises `providers.providerHandoff: true` AND both the current and target providers support context handoff.
// Bot threads remain unlocked across enabled providers. On both coding threads and bots, selecting a different provider
// while a turn is active defers the switch until the next turn unless explicitly applied via "Switch now".
import type { EngineDriver } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { useProviderEntries, useProviderHandoff } from "./context.tsx";
import { title } from "./view.ts";
import { webT } from "../i18n/index.ts";
import type { ServerProviderEntry } from "./wire.ts";

export interface ProviderLock {
  readonly driver: string;
  /** A registry agent's id: the lock holds to that agent. */
  readonly acpAgentId: string | null;
  /**
   * True when the host advertises `providerHandoff: true` and the thread's current provider supports
   * switching via context handoff; other providers that also support handoff are unlocked.
   */
  readonly handoff?: boolean;
}

export interface DeriveProviderLockOptions {
  /** True when the connected host advertises `providers.providerHandoff: true`. */
  readonly providerHandoff?: boolean;
}

type HandoffCapableEntry = {
  readonly capabilities?: {
    readonly sessions?: {
      readonly supportsProviderSwitchingViaHandoff?: boolean;
    };
  } | null | undefined;
};

type LockEntry = Pick<ServerProviderEntry, "instanceId" | "driver" | "acpAgentId"> & HandoffCapableEntry;

/** True when a provider entry reports `capabilities.sessions.supportsProviderSwitchingViaHandoff === true`. */
export function supportsProviderHandoff(entry: HandoffCapableEntry | null | undefined): boolean {
  return entry?.capabilities?.sessions?.supportsProviderSwitchingViaHandoff === true;
}

/** True when a target model selection changes the provider instance relative to the current selection. */
export function isCrossProviderSelection(
  current: { readonly instanceId: string } | null | undefined,
  next: { readonly instanceId: string } | null | undefined,
): boolean {
  return Boolean(current && next && current.instanceId !== next.instanceId);
}

/**
 * Unified cross-provider switch policy for both coding threads and bots:
 * when a turn is active, picking a model from another provider defers until the next turn
 * rather than interrupting the active turn immediately.
 */
export function shouldDeferProviderSwitch(opts: {
  readonly current: { readonly instanceId: string } | null | undefined;
  readonly next: { readonly instanceId: string } | null | undefined;
  readonly turnActive: boolean;
}): boolean {
  return opts.turnActive && isCrossProviderSelection(opts.current, opts.next);
}

/** Named provider drivers a card can reference; typed against the EngineDriver union. */
const NAMED_DRIVERS: Record<Exclude<EngineDriver, object>, true> = { codex: true, claudeAgent: true, grok: true, fx: true, antigravity: true, aside: true, opencode: true, cursor: true, muse: true, pi: true, omo: true, mhc: true };
const DRIVER_KINDS = new Set<string>([...Object.keys(NAMED_DRIVERS), "acpRegistry"]);

type LockCard = Pick<ThreadCard, "engineRef" | "engine" | "status" | "latestAnswerExcerpt" | "latestRunCompletedAt"> & Partial<Pick<ThreadCard, "kind">>;

/** True once a thread card has started (active session, non-idle status, answer, or completed run). */
export function threadHasStarted(card: LockCard | null | undefined): boolean {
  if (!card) return false;
  return card.engineRef !== null || card.status !== "idle" || card.latestAnswerExcerpt.length > 0 || (card.latestRunCompletedAt ?? null) !== null;
}

/** Null for bot threads (always unlocked) or unstarted threads; otherwise the active session's or instance's driver lock. */
export function deriveProviderLock(
  card: LockCard | null | undefined,
  entries: ReadonlyArray<LockEntry>,
  options?: DeriveProviderLockOptions,
): ProviderLock | null {
  if (!card || card.kind === "bot" || !threadHasStarted(card)) return null;
  const session = card.engineRef?.driver;
  const instanceId = card.engine.providerInstanceId;
  const currentEntry = entries.find((e) => e.instanceId === instanceId);
  const base: ProviderLock | null = session
    ? typeof session === "string"
      ? { driver: session, acpAgentId: null }
      : { driver: "acpRegistry", acpAgentId: session.acpRegistry.agentId }
    : currentEntry
      ? { driver: currentEntry.driver, acpAgentId: currentEntry.driver === "acpRegistry" ? currentEntry.acpAgentId ?? null : null }
      // A missing catalog entry must not unlock a started thread: fall back to the instance id when it names a driver.
      : DRIVER_KINDS.has(instanceId)
        ? { driver: instanceId, acpAgentId: null }
        : null;
  if (!base) return null;
  if (options?.providerHandoff === true && supportsProviderHandoff(currentEntry)) {
    return { ...base, handoff: true };
  }
  return base;
}

/** True when a provider entry satisfies the thread lock, or supports context handoff when `lock.handoff === true`. */
export function matchesProviderLock(
  entry: Pick<ServerProviderEntry, "driver" | "acpAgentId"> & HandoffCapableEntry,
  lock: ProviderLock | null,
): boolean {
  if (lock === null) return true;
  if (entry.driver === lock.driver && (lock.acpAgentId === null || entry.acpAgentId === lock.acpAgentId)) {
    return true;
  }
  return lock.handoff === true && supportsProviderHandoff(entry);
}

/** Tooltip for a provider ruled out by the thread lock. */
export const lockedProviderReason = (entry: ServerProviderEntry, lock?: ProviderLock | null) =>
  lock?.handoff === true
    ? webT("providers.lock.noHandoff", { name: title(entry) })
    : webT("providers.lock.unavailable", { name: title(entry) });

/** The lock for a thread card with the live provider list and host handoff capability (bot threads are always unlocked). */
export function useProviderLock(card: LockCard | null | undefined): ProviderLock | null {
  const entries = useProviderEntries() ?? [];
  const providerHandoff = useProviderHandoff();
  return deriveProviderLock(card, entries, { providerHandoff });
}

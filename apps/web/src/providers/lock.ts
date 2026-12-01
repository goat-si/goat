// The provider lock of a started thread, from GOAT v1 (goat 916b5ccc1b2): once a thread has started (v1
// lib/chatThreadActions.ts:124-128 threadHasStarted: a run, items or a session), its driver is locked and the model
// picker offers only that provider's models (components/ChatView.logic.ts:909-935 deriveLockedProvider); every other
// provider shows disabled with v1's reason (components/chat/ModelPickerContent.tsx:439-446 matchesLockedProvider,
// :804-805). When the host advertises `providers.providerHandoff: true` (G16) AND both the current provider and a
// target provider report `capabilities.sessions.supportsProviderSwitchingViaHandoff: true`, the lock lifts for those
// eligible providers so the person can switch mid-thread with context handoff.
//
// GOAT 2 reads it from the thread card: the session is card.engineRef (its driver is v1's runtime.providerName); a run,
// an answer or a finished run stands for v1's latestRun / itemCount.
//
// GOAT 2 difference: v1 also locks to the session instance's continuation group (ComposerControlsBar.tsx:250,
// ChatComposer.tsx:901: one shared Codex home, one Claude config dir, one registry instance). The wire carries no
// continuation key, so GOAT 2 locks to the driver, and a registry agent to its agent id. Two Codex accounts on one home
// stay open as in v1; two Claude config dirs or two instances of one registry agent stay open here where v1 disables them.
import type { EngineDriver } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { useProviderEntries, useProviderHandoff } from "./context.tsx";
import { title } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

export interface ProviderLock {
  readonly driver: string;
  /** A registry agent's id: the lock holds to that agent (v1 continuationGroupKey). */
  readonly acpAgentId: string | null;
  /**
   * True when the host advertises `providerHandoff: true` and the thread's current provider supports
   * switching via context handoff; other providers that also support handoff are unlocked.
   */
  readonly handoff?: boolean;
}

export interface DeriveProviderLockOptions {
  /** True when the connected host advertises `providers.providerHandoff: true` (G16). */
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

/** v1 ProviderDriverKind values a card can name (crates/goat2-contracts card.rs EngineDriver); typed against the union. */
const NAMED_DRIVERS: Record<Exclude<EngineDriver, object>, true> = { codex: true, claudeAgent: true, grok: true, fx: true, antigravity: true, opencode: true, cursor: true, muse: true, pi: true, omo: true };
const DRIVER_KINDS = new Set<string>([...Object.keys(NAMED_DRIVERS), "acpRegistry"]);

type LockCard = Pick<ThreadCard, "engineRef" | "engine" | "status" | "latestAnswerExcerpt" | "latestRunCompletedAt"> & Partial<Pick<ThreadCard, "kind">>;

/** v1 threadHasStarted for a GOAT 2 card. */
export function threadHasStarted(card: LockCard | null | undefined): boolean {
  if (!card) return false;
  return card.engineRef !== null || card.status !== "idle" || card.latestAnswerExcerpt.length > 0 || (card.latestRunCompletedAt ?? null) !== null;
}

/** v1 deriveLockedProvider: null for bot threads (always unlocked) or until the thread starts; then its session's driver, else its instance's driver. */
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
      // A missing catalog entry must not unlock a started thread: v1 falls back to the instance id when it names a driver.
      : DRIVER_KINDS.has(instanceId)
        ? { driver: instanceId, acpAgentId: null }
        : null;
  if (!base) return null;
  if (options?.providerHandoff === true && supportsProviderHandoff(currentEntry)) {
    return { ...base, handoff: true };
  }
  return base;
}

/** v1 matchesLockedProvider, lifted for eligible handoff targets when `lock.handoff === true`. */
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

/** Tooltip for a provider the lock rules out (v1 ModelPickerContent.tsx:804-805). */
export const lockedProviderReason = (entry: ServerProviderEntry, lock?: ProviderLock | null) =>
  lock?.handoff === true
    ? `${title(entry)} does not support switching mid-thread. Start a new thread to use it.`
    : `${title(entry)} is unavailable in this thread. Start a new thread to switch providers.`;

/** The lock for a thread card with the live provider list and host handoff capability (bot threads are always unlocked). */
export function useProviderLock(card: LockCard | null | undefined): ProviderLock | null {
  const entries = useProviderEntries() ?? [];
  const providerHandoff = useProviderHandoff();
  return deriveProviderLock(card, entries, { providerHandoff });
}

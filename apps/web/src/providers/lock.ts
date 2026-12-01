// The provider lock of a started thread, from GOAT v1 (goat 916b5ccc1b2): once a thread has started (v1
// lib/chatThreadActions.ts:124-128 threadHasStarted: a run, items or a session), its driver is locked and the model
// picker offers only that provider's models (components/ChatView.logic.ts:909-935 deriveLockedProvider); every other
// provider shows disabled with v1's reason (components/chat/ModelPickerContent.tsx:439-446 matchesLockedProvider,
// :804-805). Switching provider means starting a new thread (owner decision on gap G9).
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
import { useProviderEntries } from "./context.tsx";
import { title } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

export interface ProviderLock {
  readonly driver: string;
  /** A registry agent's id: the lock holds to that agent (v1 continuationGroupKey). */
  readonly acpAgentId: string | null;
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

/** v1 deriveLockedProvider: null for bot threads, when providerHandoff is on, or until a thread starts; then its session's driver, else its instance's driver. */
export function deriveProviderLock(
  card: LockCard | null | undefined,
  entries: ReadonlyArray<Pick<ServerProviderEntry, "instanceId" | "driver" | "acpAgentId">>,
  options?: { readonly providerHandoff?: boolean },
): ProviderLock | null {
  if (!card || card.kind === "bot" || options?.providerHandoff === true || !threadHasStarted(card)) return null;
  const session = card.engineRef?.driver;
  if (session) return typeof session === "string" ? { driver: session, acpAgentId: null } : { driver: "acpRegistry", acpAgentId: session.acpRegistry.agentId };
  const instanceId = card.engine.providerInstanceId;
  const entry = entries.find((e) => e.instanceId === instanceId);
  // A missing catalog entry must not unlock a started thread: v1 falls back to the instance id when it names a driver.
  if (entry) return { driver: entry.driver, acpAgentId: entry.driver === "acpRegistry" ? entry.acpAgentId ?? null : null };
  return DRIVER_KINDS.has(instanceId) ? { driver: instanceId, acpAgentId: null } : null;
}

/** v1 matchesLockedProvider. */
export function matchesProviderLock(entry: Pick<ServerProviderEntry, "driver" | "acpAgentId">, lock: ProviderLock | null): boolean {
  if (lock === null) return true;
  if (entry.driver !== lock.driver) return false;
  return lock.acpAgentId === null || entry.acpAgentId === lock.acpAgentId;
}

/** v1's tooltip for a provider the lock rules out (ModelPickerContent.tsx:804-805). */
export const lockedProviderReason = (entry: ServerProviderEntry) =>
  `${title(entry)} is unavailable in this thread. Start a new thread to switch providers.`;

/** The lock for a thread card with the live provider list (bot threads are always unlocked; regular threads keep G9 lock). */
export function useProviderLock(card: LockCard | null | undefined): ProviderLock | null {
  const entries = useProviderEntries() ?? [];
  return deriveProviderLock(card, entries);
}

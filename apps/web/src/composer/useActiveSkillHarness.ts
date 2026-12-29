// The harness whose skills a thread's menus put first. Every driver but "acpRegistry" names it; a registry thread's agent
// comes from the instance the thread uses.
import { useSyncExternalStore } from "react";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { ServerProviderSkill } from "@goat2/contracts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { findThreadCard } from "../host/threadIdentity.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { resolveActiveHarness } from "./skillHarness.ts";

const REGISTRY_DRIVER = "acpRegistry";
const NOOP_SUBSCRIBE = () => () => {};
const NO_ENGINE = () => null;

type Cards = Readonly<Record<string, ThreadCard>>;

/** The registry agent of a thread, as one string so the store compares it by value. */
function threadEngineKey(cards: Cards | null | undefined, threadId: string): string | null {
  const card = cards ? findThreadCard(cards, threadId) : null;
  if (!card) return null;
  const driver = card.engineRef?.driver;
  const lastAgent = typeof driver === "object" ? driver.acpRegistry.agentId : null;
  return JSON.stringify([card.engine?.modelSelection?.instanceId || card.engine?.providerInstanceId || null, lastAgent]);
}

/** `providers` is the list the thread's driver was read from, so it is the right machine's. */
function registryAgentOf(engineKey: string | null, providers: ReadonlyArray<ServerProviderEntry> | null | undefined): string | null {
  if (engineKey !== null) {
    const [instanceId, lastAgent] = JSON.parse(engineKey) as [string | null, string | null];
    return providers?.find((entry) => entry.instanceId === instanceId)?.acpAgentId ?? lastAgent;
  }
  const agents = new Set((providers ?? []).flatMap((entry) => (entry.driver === REGISTRY_DRIVER && entry.enabled && entry.acpAgentId ? [entry.acpAgentId] : [])));
  return agents.size === 1 ? ([...agents][0] ?? null) : null;
}

export function useActiveSkillHarness(input: {
  readonly threadId: string | null;
  readonly providerDriver: string | null | undefined;
  readonly providers: ReadonlyArray<ServerProviderEntry> | null | undefined;
  readonly providerSkills: ReadonlyArray<ServerProviderSkill> | null | undefined;
  readonly cardsOverride?: Cards | null | undefined;
}): string | null {
  const { threadId, providerDriver, providers, providerSkills, cardsOverride } = input;
  const client = useOptionalHostClient();
  const isRegistry = providerDriver === REGISTRY_DRIVER;
  const live = isRegistry && threadId !== null && !cardsOverride && client !== null && typeof client.subscribe === "function" && typeof client.getSnapshot === "function" ? client : null;
  const liveKey = useSyncExternalStore(
    live ? cardsSubscribeOf(live) : NOOP_SUBSCRIBE,
    live && threadId !== null ? () => threadEngineKey(live.getSnapshot()?.state?.cards, threadId) : NO_ENGINE,
    NO_ENGINE,
  );
  const engineKey = isRegistry && threadId !== null && cardsOverride ? threadEngineKey(cardsOverride, threadId) : liveKey;
  return resolveActiveHarness(providerDriver, { agentId: isRegistry ? registryAgentOf(engineKey, providers) : null, providerSkills });
}

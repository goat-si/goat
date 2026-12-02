import { describe, expect, it } from "vitest";
import {
  deriveProviderLock,
  isCrossProviderSelection,
  lockedProviderReason,
  matchesProviderLock,
  shouldDeferProviderSwitch,
  supportsProviderHandoff,
  threadHasStarted,
} from "./lock.ts";
import type { ServerProviderEntry } from "./wire.ts";

type Card = Parameters<typeof deriveProviderLock>[0] & object;
const card = (patch: Partial<Card> = {}): Card => ({
  engineRef: null, status: "idle", latestAnswerExcerpt: "", latestRunCompletedAt: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "~" },
  ...patch,
}) as Card;
const handoffCaps = (supported: boolean) => ({ sessions: { supportsProviderSwitchingViaHandoff: supported } });
const entries = [
  { instanceId: "codex", driver: "codex" },
  { instanceId: "codex-2", driver: "codex" },
  { instanceId: "claudeAgent", driver: "claudeAgent" },
  { instanceId: "acp-kimi", driver: "acpRegistry", acpAgentId: "kimi" },
  { instanceId: "acp-other", driver: "acpRegistry", acpAgentId: "other" },
];
const handoffEntries = [
  { instanceId: "codex", driver: "codex", capabilities: handoffCaps(true) },
  { instanceId: "codex-2", driver: "codex", capabilities: handoffCaps(true) },
  { instanceId: "claudeAgent", driver: "claudeAgent", capabilities: handoffCaps(true) },
  { instanceId: "cursor", driver: "cursor", capabilities: handoffCaps(true) },
  { instanceId: "acp-kimi", driver: "acpRegistry", acpAgentId: "kimi", capabilities: handoffCaps(true) },
  { instanceId: "legacy", driver: "grok", capabilities: handoffCaps(false) },
];

describe("provider lock (v1 deriveLockedProvider, gap G9)", () => {
  it("leaves a thread that has not started free (v1 threadHasStarted)", () => {
    expect(threadHasStarted(card())).toBe(false);
    expect(deriveProviderLock(card(), entries)).toBeNull();
    expect(deriveProviderLock(null, entries)).toBeNull();
  });
  it("counts a run, an answer, a finished run or a session as started", () => {
    expect(threadHasStarted(card({ status: "running" }))).toBe(true);
    expect(threadHasStarted(card({ latestAnswerExcerpt: "Done." }))).toBe(true);
    expect(threadHasStarted(card({ latestRunCompletedAt: "2026-11-29T00:00:00Z" }))).toBe(true);
    expect(threadHasStarted(card({ engineRef: { driver: "codex", id: "s" } }))).toBe(true);
  });
  it("locks to the session's driver first, as v1 locks to runtime.providerName", () => {
    // The card's instance says Claude (a change the host has not applied), the session ran on Codex: Codex holds.
    const lock = deriveProviderLock(card({ engineRef: { driver: "codex", id: "s" }, engine: { ...card().engine, providerInstanceId: "claudeAgent" } }), entries);
    expect(lock).toEqual({ driver: "codex", acpAgentId: null });
    expect(matchesProviderLock({ driver: "codex" }, lock)).toBe(true);
    expect(matchesProviderLock({ driver: "claudeAgent" }, lock)).toBe(false);
  });
  it("locks a registry agent to its own agent", () => {
    const lock = deriveProviderLock(card({ engineRef: { driver: { acpRegistry: { agentId: "kimi" } }, id: "s" } }), entries);
    expect(lock).toEqual({ driver: "acpRegistry", acpAgentId: "kimi" });
    expect(matchesProviderLock({ driver: "acpRegistry", acpAgentId: "kimi" }, lock)).toBe(true);
    expect(matchesProviderLock({ driver: "acpRegistry", acpAgentId: "other" }, lock)).toBe(false);
  });
  it("without a session uses the thread's instance; a missing catalog entry never unlocks a driver it names", () => {
    expect(deriveProviderLock(card({ status: "queued", engine: { ...card().engine, providerInstanceId: "codex-2" } }), entries)).toEqual({ driver: "codex", acpAgentId: null });
    expect(deriveProviderLock(card({ status: "queued", engine: { ...card().engine, providerInstanceId: "grok" } }), [])).toEqual({ driver: "grok", acpAgentId: null });
  });
  it("never locks bot threads even after runs or an active engineRef", () => {
    expect(
      deriveProviderLock(
        card({ kind: "bot", status: "running", latestAnswerExcerpt: "Working", engineRef: { driver: "codex", id: "s" } }),
        entries,
      ),
    ).toBeNull();
  });
  it("keeps a started regular thread locked when providerHandoff is on but no provider supports handoff (G16 below)", () => {
    expect(
      deriveProviderLock(
        card({ kind: "user", engineRef: { driver: "codex", id: "s" } }),
        entries,
        { providerHandoff: true },
      ),
    ).toEqual({ driver: "codex", acpAgentId: null });
  });
});

describe("cross-provider handoff unlock (gap G16)", () => {
  it("preserves the hard provider lock when host providerHandoff is false or omitted even if entries support handoff", () => {
    const started = card({ engineRef: { driver: "codex", id: "s1" }, latestRunCompletedAt: "2026-12-01T00:00:00Z" });
    const lockFalse = deriveProviderLock(started, handoffEntries, { providerHandoff: false });
    const lockOmitted = deriveProviderLock(started, handoffEntries);
    expect(lockFalse).toEqual({ driver: "codex", acpAgentId: null });
    expect(lockOmitted).toEqual({ driver: "codex", acpAgentId: null });
    expect(matchesProviderLock(handoffEntries[0]!, lockFalse)).toBe(true);
    expect(matchesProviderLock(handoffEntries[2]!, lockFalse)).toBe(false);
    expect(lockedProviderReason({ instanceId: "claudeAgent", driver: "claudeAgent" } as ServerProviderEntry, lockFalse)).toContain("Start a new thread to switch providers.");
  });

  it("lifts the lock for eligible enabled providers when host providerHandoff is true and both providers support handoff", () => {
    const started = card({ engineRef: { driver: "codex", id: "s1" }, latestRunCompletedAt: "2026-12-01T00:00:00Z" });
    const lock = deriveProviderLock(started, handoffEntries, { providerHandoff: true });
    expect(lock).toEqual({ driver: "codex", acpAgentId: null, handoff: true });
    expect(supportsProviderHandoff(handoffEntries[0])).toBe(true);
    expect(supportsProviderHandoff(handoffEntries[5])).toBe(false);
    expect(matchesProviderLock(handoffEntries[0]!, lock)).toBe(true);
    expect(matchesProviderLock(handoffEntries[2]!, lock)).toBe(true);
    expect(matchesProviderLock(handoffEntries[3]!, lock)).toBe(true);
    expect(matchesProviderLock(handoffEntries[4]!, lock)).toBe(true);
    // A provider whose driver does not support handoff remains locked out with a specific reason.
    expect(matchesProviderLock(handoffEntries[5]!, lock)).toBe(false);
    expect(lockedProviderReason({ instanceId: "legacy", driver: "grok" } as ServerProviderEntry, lock)).toContain("does not support switching mid-thread");
  });

  it("keeps the lock active when the current provider does not support handoff even if host providerHandoff is true", () => {
    const startedOnLegacy = card({
      engineRef: { driver: "grok", id: "s1" },
      engine: { ...card().engine, providerInstanceId: "legacy", modelSelection: { instanceId: "legacy", model: "grok-code" } },
      latestRunCompletedAt: "2026-12-01T00:00:00Z",
    });
    const lock = deriveProviderLock(startedOnLegacy, handoffEntries, { providerHandoff: true });
    expect(lock).toEqual({ driver: "grok", acpAgentId: null });
    expect(matchesProviderLock(handoffEntries[5]!, lock)).toBe(true);
    expect(matchesProviderLock(handoffEntries[0]!, lock)).toBe(false);
    expect(matchesProviderLock(handoffEntries[2]!, lock)).toBe(false);
  });

  it("keeps multi-provider handoff unlocked across consecutive provider switches (codex -> claudeAgent -> cursor)", () => {
    // After provider.switched, engineRef is cleared while latestRunCompletedAt keeps the thread started.
    const afterSwitchB = card({
      engineRef: null,
      latestRunCompletedAt: "2026-12-01T00:00:00Z",
      engine: { ...card().engine, providerInstanceId: "claudeAgent", modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" } },
    });
    const lockB = deriveProviderLock(afterSwitchB, handoffEntries, { providerHandoff: true });
    expect(lockB).toEqual({ driver: "claudeAgent", acpAgentId: null, handoff: true });
    expect(matchesProviderLock(handoffEntries[3]!, lockB)).toBe(true); // cursor
    expect(matchesProviderLock(handoffEntries[0]!, lockB)).toBe(true); // back to codex
    expect(matchesProviderLock(handoffEntries[4]!, lockB)).toBe(true); // acp-kimi
    expect(matchesProviderLock(handoffEntries[5]!, lockB)).toBe(false); // legacy
  });
});

describe("unified deferred cross-provider switch policy (coding threads & bots)", () => {
  it("detects cross-provider selections regardless of model slug", () => {
    expect(isCrossProviderSelection({ instanceId: "codex" }, { instanceId: "claudeAgent" })).toBe(true);
    expect(isCrossProviderSelection({ instanceId: "codex" }, { instanceId: "codex" })).toBe(false);
    expect(isCrossProviderSelection(null, { instanceId: "claudeAgent" })).toBe(false);
    expect(isCrossProviderSelection({ instanceId: "codex" }, null)).toBe(false);
  });

  it("defers cross-provider switches while a turn is active on both coding threads and bots", () => {
    const codingCard = card({ kind: "user", status: "running", engineRef: { driver: "codex", id: "s1" } });
    const botCard = card({ kind: "bot", status: "running", engineRef: { driver: "codex", id: "s2" } });

    const codingLock = deriveProviderLock(codingCard, handoffEntries, { providerHandoff: true });
    const botLock = deriveProviderLock(botCard, handoffEntries, { providerHandoff: true });
    expect(codingLock).toEqual({ driver: "codex", acpAgentId: null, handoff: true });
    expect(botLock).toBeNull();

    // Both coding threads and bots defer when switching across providers during an active turn.
    expect(
      shouldDeferProviderSwitch({
        current: codingCard.engine.modelSelection,
        next: { instanceId: "claudeAgent" },
        turnActive: true,
      }),
    ).toBe(true);
    expect(
      shouldDeferProviderSwitch({
        current: botCard.engine.modelSelection,
        next: { instanceId: "claudeAgent" },
        turnActive: true,
      }),
    ).toBe(true);

    // Same-provider model changes and idle threads do not defer.
    expect(
      shouldDeferProviderSwitch({
        current: codingCard.engine.modelSelection,
        next: { instanceId: "codex" },
        turnActive: true,
      }),
    ).toBe(false);
    expect(
      shouldDeferProviderSwitch({
        current: botCard.engine.modelSelection,
        next: { instanceId: "claudeAgent" },
        turnActive: false,
      }),
    ).toBe(false);
  });
});

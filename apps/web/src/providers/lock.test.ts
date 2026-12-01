import { describe, expect, it } from "vitest";
import { deriveProviderLock, matchesProviderLock, threadHasStarted } from "./lock.ts";

type Card = Parameters<typeof deriveProviderLock>[0] & object;
const card = (patch: Partial<Card> = {}): Card => ({
  engineRef: null, status: "idle", latestAnswerExcerpt: "", latestRunCompletedAt: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "~" },
  ...patch,
}) as Card;
const entries = [
  { instanceId: "codex", driver: "codex" },
  { instanceId: "codex-2", driver: "codex" },
  { instanceId: "claudeAgent", driver: "claudeAgent" },
  { instanceId: "acp-kimi", driver: "acpRegistry", acpAgentId: "kimi" },
  { instanceId: "acp-other", driver: "acpRegistry", acpAgentId: "other" },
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
  it("unlocks started threads when providerHandoff is enabled", () => {
    expect(
      deriveProviderLock(
        card({ kind: "user", engineRef: { driver: "codex", id: "s" } }),
        entries,
        { providerHandoff: true },
      ),
    ).toBeNull();
  });
});

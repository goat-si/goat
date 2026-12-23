import { afterEach, describe, expect, it, vi } from "vitest";
import type { SecretsStorePort } from "../settings/secrets/types.ts";
import {
  extractIsolatedSecrets,
  formatMaskedSecretPreview,
} from "./composerSecretIsolation.ts";
import {
  clearIsolatedSecretsForScope,
  consumeRawIsolatedSecret,
  dismissIsolatedSecret,
  getIsolatedSecretChips,
  isolateSecretsInScope,
  normalizeComposerSecretScope,
  renameIsolatedSecret,
  secretScopeForRawDraftKey,
  vaultAllIsolatedSecrets,
  vaultIsolatedSecret,
} from "./composerSecretStore.ts";

const TEST_OPENAI_KEY = "sk-proj-1234567890abcdef9876";
const TEST_GH_TOKEN = "ghp_1234567890abcdefghij432100";
const TEST_GOOGLE_KEY = "AIzaSyD1234567890abcdef1234567890abcd77";
const TEST_AWS_KEY = "AKIAIOSFODNN7EXAMPLE";

function makeMockStore(
  createImpl?: SecretsStorePort["createSecret"],
): SecretsStorePort {
  return {
    listSecrets: vi.fn(async () => ({ ok: true as const, secrets: [] })),
    createSecret:
      createImpl ??
      vi.fn(async (input) => ({
        ok: true as const,
        entry: {
          id: `id_${input.name}`,
          name: input.name,
          scope: input.scope,
          source: "local_vault" as const,
          createdAt: "2026-12-20T00:00:00.000Z",
        },
      })),
    rotateSecret: vi.fn(async () => ({ ok: true as const })),
    revokeSecret: vi.fn(async () => ({ ok: true as const })),
  };
}

describe("composerSecretIsolation", () => {
  afterEach(() => {
    clearIsolatedSecretsForScope("draft:thr_test");
    clearIsolatedSecretsForScope("draft:new");
    clearIsolatedSecretsForScope("draft:bot:b1");
  });

  it("extracts high-confidence secrets across .env, JSON, CLI flags, query params, and Authorization headers", () => {
    const pasted = [
      `OPENAI_API_KEY=${TEST_OPENAI_KEY}`,
      `{"token":"${TEST_GH_TOKEN}"}`,
      `curl -H "Authorization: Bearer ${TEST_OPENAI_KEY}" https://example.com?key=${TEST_GOOGLE_KEY}`,
      `AWS=${TEST_AWS_KEY}`,
    ].join("\n");

    const result = extractIsolatedSecrets({ text: pasted });
    expect(result.extracted).toHaveLength(5);
    expect(result.redactedText).not.toContain(TEST_OPENAI_KEY);
    expect(result.redactedText).not.toContain(TEST_GH_TOKEN);
    expect(result.redactedText).not.toContain(TEST_GOOGLE_KEY);
    expect(result.redactedText).not.toContain(TEST_AWS_KEY);
    // Preserves space after "Bearer " and surrounding syntax.
    expect(result.redactedText).toContain("Authorization: Bearer [secret:API_KEY_9876]");
    expect(result.redactedText).toContain("OPENAI_API_KEY=[secret:OPENAI_API_KEY]");
  });

  it("formats masked previews without exposing interior secret bytes or PEM contents", () => {
    expect(formatMaskedSecretPreview(TEST_OPENAI_KEY, "openai-style-key")).toBe("sk-••••9876");
    expect(formatMaskedSecretPreview(TEST_GH_TOKEN, "github-token")).toBe("ghp_••••2100");
    expect(
      formatMaskedSecretPreview(
        "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQ==\n-----END PRIVATE KEY-----",
        "pem-private-key-block",
      ),
    ).toBe("PEM •••• KEY");
    expect(formatMaskedSecretPreview("short", "bearer-auth")).toBe("••••••••");
  });

  it("deduplicates placeholder names against existing chips and existing draft text", () => {
    const result = extractIsolatedSecrets({
      text: `Use ${TEST_OPENAI_KEY}`,
      existingNames: new Set(["API_KEY_9876"]),
      existingDraftText: "Already has [secret:API_KEY_9876_2] here",
    });
    expect(result.extracted).toHaveLength(1);
    expect(result.extracted[0]?.suggestedName).toBe("API_KEY_9876_3");
    expect(result.redactedText).toBe("Use [secret:API_KEY_9876_3]");
  });

  it("normalizes thread, side, new-thread, and bot draftIdentity to the exact scope a sent draft uses", () => {
    expect(normalizeComposerSecretScope("thread:thr_42:draft", "i1")).toBe("draft:thr_42");
    expect(normalizeComposerSecretScope("side:thr_42:draft", "i1")).toBe("draft:thr_42");
    expect(normalizeComposerSecretScope("thread:new:draft", "i1")).toBe("draft:new");
    expect(normalizeComposerSecretScope("bot:b1:draft", "i1")).toBe("draft:bot:b1");
    expect(normalizeComposerSecretScope("thread:thr_42:q_99", "i1")).toBe("edit:thread:thr_42:q_99");
    expect(normalizeComposerSecretScope(undefined, "unique_1")).toBe("instance:unique_1");

    const extracted = extractIsolatedSecrets({ text: TEST_OPENAI_KEY }).extracted;
    isolateSecretsInScope("draft:thr_test", extracted);
    expect(getIsolatedSecretChips("draft:thr_test")).toHaveLength(1);
    clearIsolatedSecretsForScope(secretScopeForRawDraftKey("thr_test"));
    expect(getIsolatedSecretChips("draft:thr_test")).toHaveLength(0);
  });

  it("keeps raw secrets out of React chip snapshots and scrubs RAM on vault, dismiss, and unmask", async () => {
    const scope = "draft:thr_test";
    const { extracted } = extractIsolatedSecrets({
      text: `${TEST_OPENAI_KEY} ${TEST_GH_TOKEN}`,
    });
    const chips = isolateSecretsInScope(scope, extracted);
    expect(chips).toHaveLength(2);

    // Chip snapshots must NEVER contain the raw secret bytes anywhere in serialized JSON.
    const serialized = JSON.stringify(getIsolatedSecretChips(scope));
    expect(serialized).not.toContain(TEST_OPENAI_KEY);
    expect(serialized).not.toContain(TEST_GH_TOKEN);

    // A taken name is never replaced by a second one: after a lost reply that would save the same key twice.
    const createSpy = vi.fn<SecretsStorePort["createSecret"]>(async (input) => {
      if (input.name === "API_KEY_9876") {
        return { ok: false as const, message: "already exists", code: "already_exists" as const };
      }
      return {
        ok: true as const,
        entry: {
          id: `sec_${input.name}`,
          name: input.name,
          scope: input.scope,
          source: "local_vault" as const,
          createdAt: "2026-12-20T00:00:00.000Z",
        },
      };
    });
    const store = makeMockStore(createSpy);
    const replacements: Array<[string, string]> = [];
    const firstChip = chips[0];
    expect(firstChip).toBeDefined();

    const outcome = await vaultIsolatedSecret(scope, firstChip!.id, store, {
      description: "Saved from composer",
      onReplacePlaceholder: (placeholder, replacement) => {
        replacements.push([placeholder, replacement]);
      },
    });
    expect(outcome).toEqual({ ok: false, errorMessage: "already exists" });
    expect(createSpy).toHaveBeenCalledTimes(1);
    expect(replacements).toEqual([]);

    // The person renames it, and the second save forgets the value.
    expect(renameIsolatedSecret(scope, firstChip!.id, "DEPLOY_KEY").ok).toBe(true);
    const renamed = await vaultIsolatedSecret(scope, firstChip!.id, store, {
      description: "Saved from composer",
      onReplacePlaceholder: (placeholder, replacement) => {
        replacements.push([placeholder, replacement]);
      },
    });
    expect(renamed).toEqual({ ok: true, vaultRef: "vault:DEPLOY_KEY" });
    expect(replacements).toEqual([["[secret:DEPLOY_KEY]", "vault:DEPLOY_KEY"]]);
    // Raw value was scrubbed from RAM: consuming it afterwards returns null.
    expect(consumeRawIsolatedSecret(scope, firstChip!.id)).toBeNull();

    // Dismissing second chip scrubs RAM and returns its placeholder for removal.
    const secondChip = chips[1];
    expect(secondChip).toBeDefined();
    const dismissed = dismissIsolatedSecret(scope, secondChip!.id);
    expect(dismissed).toEqual({ placeholder: "[secret:GITHUB_TOKEN_2100]", wasVaulted: false });
    expect(consumeRawIsolatedSecret(scope, secondChip!.id)).toBeNull();
  });

  it("supports sequential batch vaulting and preserves RAM value when vaulting fails", async () => {
    const scope = "draft:thr_test";
    const { extracted } = extractIsolatedSecrets({
      text: `${TEST_OPENAI_KEY} and ${TEST_GH_TOKEN}`,
    });
    isolateSecretsInScope(scope, extracted);

    const failingStore = makeMockStore(async (input) => {
      if (input.name.startsWith("GITHUB")) {
        return { ok: false as const, message: "Vault unavailable", code: "unavailable" as const };
      }
      return {
        ok: true as const,
        entry: {
          id: `id_${input.name}`,
          name: input.name,
          scope: input.scope,
          source: "local_vault" as const,
          createdAt: "2026-12-20T00:00:00.000Z",
        },
      };
    });

    const replacements: Array<[string, string]> = [];
    const summary = await vaultAllIsolatedSecrets(scope, failingStore, {
      description: "Saved from composer",
      onReplacePlaceholder: (placeholder, replacement) => {
        replacements.push([placeholder, replacement]);
      },
    });
    expect(summary).toEqual({ vaultedCount: 1, failedCount: 1 });
    expect(replacements).toEqual([["[secret:API_KEY_9876]", "vault:API_KEY_9876"]]);

    // Failed chip stays in error state with RAM secret intact so user can intentionally unmask or retry.
    const remaining = getIsolatedSecretChips(scope);
    const failed = remaining.find((chip) => chip.status === "error");
    expect(failed?.errorMessage).toBe("Vault unavailable");
    const unmasked = consumeRawIsolatedSecret(scope, failed!.id);
    expect(unmasked?.rawValue).toBe(TEST_GH_TOKEN);
  });

  it("handles a paste with thousands of assignments", () => {
    const lines = Array.from({ length: 5000 }, (_, index) => "API_TOKEN=value" + index + "x");
    const { extracted, redactedText } = extractIsolatedSecrets({ text: lines.join("\n") });
    expect(extracted).toHaveLength(5000);
    expect(redactedText).not.toContain("value4999x");
    expect(isolateSecretsInScope("draft:thr_test", extracted)).toHaveLength(5000);
  });
});

describe("overlapping matches", () => {
  it("leaves no part of a password next to a key block on the same line", () => {
    const block = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQ==\n-----END PRIVATE KEY-----";
    const { redactedText, extracted } = extractIsolatedSecrets({ text: "DB_PASSWORD=Hunter2-prefix " + block });
    expect(redactedText).not.toContain("Hunter2");
    expect(extracted.map((item) => item.rawValue).join("")).toContain("Hunter2-prefix");
  });
});

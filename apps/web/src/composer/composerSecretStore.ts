// Memory-only store for intercepted composer secret chips and 1-click single/batch vaulting.
// Security invariant: raw secret strings live ONLY in the private non-exported `rawSecretsById` Map.
// They are never placed on React snapshot objects, DOM attributes, localStorage, or IndexedDB drafts.
import { useSyncExternalStore } from "react";
import type { SecretsStorePort } from "../settings/secrets/types.ts";
import type { WebTranslationKey } from "../i18n/index.ts";
import type { ExtractedComposerSecret } from "./composerSecretIsolation.ts";

export type IsolatedSecretStatus = "isolated" | "vaulting" | "vaulted" | "error";

/**
 * Metadata-only chip snapshot safe for React state and DOM rendering.
 * Structurally omits the raw secret value.
 */
export interface IsolatedSecretChip {
  readonly id: string;
  readonly scopeKey: string;
  readonly ruleId: string;
  readonly categoryKey: WebTranslationKey;
  readonly suggestedName: string;
  readonly maskedPreview: string;
  readonly placeholder: string;
  readonly status: IsolatedSecretStatus;
  readonly vaultRef?: string | undefined;
  readonly errorMessage?: string | undefined;
}

export type PlaceholderReplacer = (placeholder: string, replacement: string) => void;

const EMPTY_CHIPS: ReadonlyArray<IsolatedSecretChip> = Object.freeze([]);
const MAX_VAULT_SUFFIX_ATTEMPTS = 4;

// Private RAM-only storage for raw secret bytes, decoupled from React snapshots.
const rawSecretsById = new Map<string, string>();
const chipsByScope = new Map<string, ReadonlyArray<IsolatedSecretChip>>();
const inFlightVaultIds = new Set<string>();
const listeners = new Set<() => void>();

let chipSeq = 0;

function emit(): void {
  for (const listener of listeners) listener();
}

function nextChipId(): string {
  chipSeq += 1;
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `sec_${crypto.randomUUID().slice(0, 12)}`;
  }
  return `sec_${chipSeq}`;
}

/**
 * Normalizes a ComposerPromptEditor `draftIdentity` into the canonical secret scope shared with
 * `useThreadComposerState` (`clearIsolatedSecretsForDraft`).
 * - `"thread:<key>:draft"` / `"side:<key>:draft"` -> `"draft:<key>"`
 * - `"<key>:draft"` -> `"draft:<key>"`
 * - non-draft editing identities -> `"edit:<draftIdentity>"`
 * - absent `draftIdentity` -> unique per-editor-instance scope (never a shared default bucket)
 */
export function normalizeComposerSecretScope(
  draftIdentity: string | null | undefined,
  instanceId: string,
): string {
  if (!draftIdentity) return `instance:${instanceId}`;
  if (draftIdentity.endsWith(":draft")) {
    const withoutSuffix = draftIdentity.slice(0, -":draft".length);
    if (withoutSuffix.startsWith("thread:")) {
      return `draft:${withoutSuffix.slice("thread:".length)}`;
    }
    if (withoutSuffix.startsWith("side:")) {
      return `draft:${withoutSuffix.slice("side:".length)}`;
    }
    return `draft:${withoutSuffix}`;
  }
  return `edit:${draftIdentity}`;
}

export function secretScopeForRawDraftKey(rawDraftKey: string | null | undefined): string {
  return `draft:${rawDraftKey ?? "new"}`;
}

export function getIsolatedSecretChips(scopeKey: string): ReadonlyArray<IsolatedSecretChip> {
  return chipsByScope.get(scopeKey) ?? EMPTY_CHIPS;
}

export function getIsolatedSecretNames(scopeKey: string): ReadonlySet<string> {
  const chips = chipsByScope.get(scopeKey);
  if (!chips || chips.length === 0) return new Set();
  return new Set(chips.map((chip) => chip.suggestedName));
}

function subscribeIsolatedSecrets(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useIsolatedSecretChips(scopeKey: string): ReadonlyArray<IsolatedSecretChip> {
  return useSyncExternalStore(
    subscribeIsolatedSecrets,
    () => getIsolatedSecretChips(scopeKey),
    () => EMPTY_CHIPS,
  );
}

/**
 * Records extracted secrets into RAM-only storage and appends metadata-only chips to `scopeKey`.
 */
export function isolateSecretsInScope(
  scopeKey: string,
  extracted: ReadonlyArray<ExtractedComposerSecret>,
): ReadonlyArray<IsolatedSecretChip> {
  if (extracted.length === 0) return EMPTY_CHIPS;
  const existing = chipsByScope.get(scopeKey) ?? EMPTY_CHIPS;
  const created: IsolatedSecretChip[] = [];

  for (const item of extracted) {
    const id = nextChipId();
    rawSecretsById.set(id, item.rawValue);
    created.push({
      id,
      scopeKey,
      ruleId: item.ruleId,
      categoryKey: item.categoryKey,
      suggestedName: item.suggestedName,
      maskedPreview: item.maskedPreview,
      placeholder: item.placeholder,
      status: "isolated",
    });
  }

  chipsByScope.set(scopeKey, Object.freeze([...existing, ...created]));
  emit();
  return created;
}

function updateChipInScope(
  scopeKey: string,
  chipId: string,
  updater: (chip: IsolatedSecretChip) => IsolatedSecretChip,
): boolean {
  const existing = chipsByScope.get(scopeKey);
  if (!existing) return false;
  const idx = existing.findIndex((chip) => chip.id === chipId);
  if (idx === -1) return false;
  const next = existing.slice();
  const current = next[idx];
  if (!current) return false;
  next[idx] = updater(current);
  chipsByScope.set(scopeKey, Object.freeze(next));
  emit();
  return true;
}

function removeChipFromScope(scopeKey: string, chipId: string): IsolatedSecretChip | null {
  const existing = chipsByScope.get(scopeKey);
  if (!existing) return null;
  const target = existing.find((chip) => chip.id === chipId) ?? null;
  if (!target) return null;
  const remaining = existing.filter((chip) => chip.id !== chipId);
  if (remaining.length === 0) {
    chipsByScope.delete(scopeKey);
  } else {
    chipsByScope.set(scopeKey, Object.freeze(remaining));
  }
  emit();
  return target;
}

/**
 * Discards a chip and immediately scrubs its raw secret bytes from RAM.
 * Returns the chip's placeholder when it was still unvaulted so the caller can remove it from the draft.
 */
export function dismissIsolatedSecret(
  scopeKey: string,
  chipId: string,
): { readonly placeholder: string; readonly wasVaulted: boolean } | null {
  rawSecretsById.delete(chipId);
  inFlightVaultIds.delete(chipId);
  const removed = removeChipFromScope(scopeKey, chipId);
  if (!removed) return null;
  return {
    placeholder: removed.placeholder,
    wasVaulted: removed.status === "vaulted",
  };
}

/**
 * Intentionally unmasks an isolated secret once: removes the chip, scrubs RAM, and returns the raw
 * value + placeholder so the caller can insert it explicitly into the editor.
 */
export function consumeRawIsolatedSecret(
  scopeKey: string,
  chipId: string,
): { readonly rawValue: string; readonly placeholder: string } | null {
  if (inFlightVaultIds.has(chipId)) return null;
  const rawValue = rawSecretsById.get(chipId);
  if (rawValue === undefined) return null;
  rawSecretsById.delete(chipId);
  const removed = removeChipFromScope(scopeKey, chipId);
  if (!removed) return null;
  return {
    rawValue,
    placeholder: removed.placeholder,
  };
}

/**
 * Clears every isolated secret chip and scrubs all associated raw secret bytes for `scopeKey`.
 */
export function clearIsolatedSecretsForScope(scopeKey: string): void {
  const existing = chipsByScope.get(scopeKey);
  if (!existing || existing.length === 0) return;
  for (const chip of existing) {
    rawSecretsById.delete(chip.id);
    inFlightVaultIds.delete(chip.id);
  }
  chipsByScope.delete(scopeKey);
  emit();
}

/**
 * Clears isolated secrets for a thread/bot draft scope (called on send, stash, history recall).
 */
export function clearIsolatedSecretsForDraft(rawDraftKey: string | null | undefined): void {
  clearIsolatedSecretsForScope(secretScopeForRawDraftKey(rawDraftKey));
}

export interface VaultChipOutcome {
  readonly ok: boolean;
  readonly vaultRef?: string | undefined;
  readonly errorMessage?: string | undefined;
}

/**
 * Saves one isolated secret to ManagedSecretsVault via `store.createSecret`.
 * On success: immediately scrubs RAM, marks chip vaulted, and replaces its placeholder with `vault:<name>`.
 * On failure or `already_exists` exhaustion: preserves the raw value in RAM so the user can retry or dismiss.
 */
export async function vaultIsolatedSecret(
  scopeKey: string,
  chipId: string,
  store: SecretsStorePort,
  options: {
    readonly description: string;
    readonly onReplacePlaceholder: PlaceholderReplacer;
    readonly isScopeStillActive?: () => boolean;
  },
): Promise<VaultChipOutcome> {
  if (inFlightVaultIds.has(chipId)) return { ok: false };
  const chip = getIsolatedSecretChips(scopeKey).find((item) => item.id === chipId);
  const rawValue = rawSecretsById.get(chipId);
  if (!chip || chip.status === "vaulted" || rawValue === undefined) {
    return { ok: false };
  }

  inFlightVaultIds.add(chipId);
  updateChipInScope(scopeKey, chipId, (current) => ({
    ...current,
    status: "vaulting",
    errorMessage: undefined,
  }));

  try {
    let lastError = "";
    for (let attempt = 0; attempt < MAX_VAULT_SUFFIX_ATTEMPTS; attempt += 1) {
      // Stop immediately if the chip was dismissed or scrubbed while a previous attempt was in flight.
      if (!rawSecretsById.has(chipId)) {
        return { ok: false };
      }
      const candidateName = attempt === 0 ? chip.suggestedName : `${chip.suggestedName}_${attempt + 1}`;
      const result = await store.createSecret({
        name: candidateName,
        scope: "global",
        description: options.description,
        value: rawValue,
      });

      if (result.ok) {
        const savedName = result.entry?.name ?? candidateName;
        const vaultRef = `vault:${savedName}`;
        // Always scrub RAM immediately once stored in the host vault.
        rawSecretsById.delete(chipId);

        const stillPresent = getIsolatedSecretChips(scopeKey).some((item) => item.id === chipId);
        if (stillPresent) {
          updateChipInScope(scopeKey, chipId, (current) => ({
            ...current,
            suggestedName: savedName,
            status: "vaulted",
            vaultRef,
            errorMessage: undefined,
          }));
          if (!options.isScopeStillActive || options.isScopeStillActive()) {
            options.onReplacePlaceholder(chip.placeholder, vaultRef);
          }
        }
        return { ok: true, vaultRef };
      }

      lastError = result.message;
      if (result.code !== "already_exists") {
        break;
      }
    }

    // Preserve rawValue in RAM on failure so user can retry, dismiss, or unmask intentionally.
    updateChipInScope(scopeKey, chipId, (current) => ({
      ...current,
      status: "error",
      errorMessage: lastError,
    }));
    return { ok: false, errorMessage: lastError };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    updateChipInScope(scopeKey, chipId, (current) => ({
      ...current,
      status: "error",
      errorMessage: message,
    }));
    return { ok: false, errorMessage: message };
  } finally {
    inFlightVaultIds.delete(chipId);
  }
}

/**
 * Sequentially vaults every unvaulted (`isolated` or `error`) secret chip in `scopeKey`.
 */
export async function vaultAllIsolatedSecrets(
  scopeKey: string,
  store: SecretsStorePort,
  options: {
    readonly description: string;
    readonly onReplacePlaceholder: PlaceholderReplacer;
    readonly isScopeStillActive?: () => boolean;
  },
): Promise<{ readonly vaultedCount: number; readonly failedCount: number }> {
  const candidates = getIsolatedSecretChips(scopeKey).filter(
    (chip) => chip.status === "isolated" || chip.status === "error",
  );
  let vaultedCount = 0;
  let failedCount = 0;

  for (const chip of candidates) {
    const outcome = await vaultIsolatedSecret(scopeKey, chip.id, store, options);
    if (outcome.ok) vaultedCount += 1;
    else failedCount += 1;
  }

  return { vaultedCount, failedCount };
}

// React binding for keys pasted into the composer. The values live in the client-runtime pending key store, in memory
// only: they are never placed on React snapshots, DOM attributes, localStorage, or IndexedDB drafts.
import { useSyncExternalStore } from "react";
import {
  createPendingKeyStore,
  type PendingKey,
  type PlaceholderChange,
  type RenameResult,
} from "@goat2/client-runtime/secret-pending-keys";
import type { WebTranslationKey } from "../i18n/index.ts";
import type { SecretsStorePort } from "../settings/secrets/types.ts";
import type { ExtractedComposerSecret } from "./composerSecretIsolation.ts";

export type IsolatedSecretStatus = "isolated" | "vaulting" | "vaulted" | "error";

/** Chip data that is safe to render. It structurally omits the value. */
export interface IsolatedSecretChip {
  readonly id: string;
  readonly scopeKey: string;
  readonly ruleId: string;
  readonly categoryKey: WebTranslationKey;
  readonly suggestedName: string;
  readonly maskedPreview: string;
  readonly placeholder: string;
  readonly status: IsolatedSecretStatus;
  readonly duplicateOfId?: string | undefined;
  readonly vaultRef?: string | undefined;
  readonly errorMessage?: string | undefined;
}

export type PlaceholderReplacer = (placeholder: string, replacement: string) => void;

interface ChipMeta {
  readonly ruleId: string;
  readonly categoryKey: WebTranslationKey;
}

const STATUS: Readonly<Record<PendingKey["status"], IsolatedSecretStatus>> = {
  pending: "isolated",
  saving: "vaulting",
  saved: "vaulted",
  error: "error",
};

const EMPTY_CHIPS: ReadonlyArray<IsolatedSecretChip> = Object.freeze([]);

const keys = createPendingKeyStore<ChipMeta>({ nextId: () => "sec_" + crypto.randomUUID().slice(0, 12) });

// The store returns the same list until something changes, so its chips can be reused for React.
const chipsByList = new WeakMap<ReadonlyArray<PendingKey<ChipMeta>>, ReadonlyArray<IsolatedSecretChip>>();

function toChip(key: PendingKey<ChipMeta>): IsolatedSecretChip {
  return {
    id: key.id,
    scopeKey: key.scopeKey,
    ruleId: key.meta.ruleId,
    categoryKey: key.meta.categoryKey,
    suggestedName: key.name,
    maskedPreview: key.maskedPreview,
    placeholder: key.placeholder,
    status: STATUS[key.status],
    ...(key.duplicateOfId ? { duplicateOfId: key.duplicateOfId } : {}),
    ...(key.savedRef ? { vaultRef: key.savedRef } : {}),
    ...(key.errorMessage ? { errorMessage: key.errorMessage } : {}),
  };
}

/**
 * Normalizes a ComposerPromptEditor `draftIdentity` into the canonical secret scope shared with
 * `useThreadComposerState`.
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
  if (!draftIdentity.endsWith(":draft")) return `edit:${draftIdentity}`;
  const key = draftIdentity.slice(0, -":draft".length);
  if (key.startsWith("thread:")) return `draft:${key.slice("thread:".length)}`;
  if (key.startsWith("side:")) return `draft:${key.slice("side:".length)}`;
  return `draft:${key}`;
}

export function secretScopeForRawDraftKey(rawDraftKey: string | null | undefined): string {
  return `draft:${rawDraftKey ?? "new"}`;
}

/** The thread key a draft scope belongs to, or null for a new thread, a bot or an edit. */
export function threadKeyForSecretScope(scopeKey: string): string | null {
  if (!scopeKey.startsWith("draft:")) return null;
  const key = scopeKey.slice("draft:".length);
  return key === "new" || key.startsWith("bot:") ? null : key;
}

export function getIsolatedSecretChips(scopeKey: string): ReadonlyArray<IsolatedSecretChip> {
  const list = keys.list(scopeKey);
  if (list.length === 0) return EMPTY_CHIPS;
  const cached = chipsByList.get(list);
  if (cached) return cached;
  const chips = Object.freeze(list.map(toChip));
  chipsByList.set(list, chips);
  return chips;
}

export function getIsolatedSecretNames(scopeKey: string): ReadonlySet<string> {
  return new Set(getIsolatedSecretChips(scopeKey).map((chip) => chip.suggestedName));
}

export function useIsolatedSecretChips(scopeKey: string): ReadonlyArray<IsolatedSecretChip> {
  return useSyncExternalStore(
    keys.subscribe,
    () => getIsolatedSecretChips(scopeKey),
    () => EMPTY_CHIPS,
  );
}

/** Keeps extracted secrets in memory. A value already held here returns its existing chip. */
export function isolateSecretsInScope(
  scopeKey: string,
  extracted: ReadonlyArray<ExtractedComposerSecret>,
): ReadonlyArray<IsolatedSecretChip> {
  if (extracted.length === 0) return EMPTY_CHIPS;
  return keys
    .add(
      scopeKey,
      extracted.map((item) => ({
        name: item.suggestedName,
        value: item.rawValue,
        maskedPreview: item.maskedPreview,
        meta: { ruleId: item.ruleId, categoryKey: item.categoryKey },
        ...(item.wantedName ? { wantedName: item.wantedName } : {}),
      })),
    )
    .map(toChip);
}

/** The value for a protected reveal or an explicit fill. Callers must not keep it in component state. */
export function readIsolatedSecret(chipId: string): string | undefined {
  return keys.read(chipId);
}

export function renameIsolatedSecret(scopeKey: string, chipId: string, name: string): RenameResult {
  return keys.rename(scopeKey, chipId, name);
}

export function replaceOlderIsolatedSecret(scopeKey: string, chipId: string): PlaceholderChange | null {
  return keys.replaceDuplicate(scopeKey, chipId);
}

/** Forgets a chip and its value. Returns its placeholder so the caller can remove it from the draft. */
export function dismissIsolatedSecret(
  scopeKey: string,
  chipId: string,
): { readonly placeholder: string; readonly wasVaulted: boolean } | null {
  const removed = keys.remove(scopeKey, chipId);
  return removed ? { placeholder: removed.placeholder, wasVaulted: removed.status === "saved" } : null;
}

/** Hands the value over once, for a confirmed "paste as is", and forgets it. */
export function consumeRawIsolatedSecret(
  scopeKey: string,
  chipId: string,
): { readonly rawValue: string; readonly placeholder: string } | null {
  const taken = keys.take(scopeKey, chipId);
  return taken ? { rawValue: taken.value, placeholder: taken.placeholder } : null;
}

export function clearIsolatedSecretsForScope(scopeKey: string): void {
  keys.clearScope(scopeKey);
}

/** After a send: keys already in the vault leave the strip, undecided ones stay for the agent's request. */
export function dropVaultedSecretsForDraft(rawDraftKey: string | null | undefined): void {
  keys.dropSaved(secretScopeForRawDraftKey(rawDraftKey));
}

/** A new thread's keys follow it to the thread its first message created. */
export function moveNewThreadSecrets(threadKey: string): void {
  keys.moveScope(secretScopeForRawDraftKey(null), secretScopeForRawDraftKey(threadKey));
}

/**
 * Saving an edited message sends only the names of its keys, so the keys move to the thread, where a card can still ask
 * for them. Other edit surfaces have no thread, and their keys are forgotten.
 */
export function keepSecretsOfEdit(editScope: string): void {
  const identity = editScope.startsWith("edit:") ? editScope.slice("edit:".length) : "";
  const kind = ["thread:", "side:"].find((prefix) => identity.startsWith(prefix));
  const threadKey = kind ? identity.slice(kind.length, identity.lastIndexOf(":")) : "";
  if (threadKey === "" || threadKey === "new") keys.clearScope(editScope);
  else keys.moveScope(editScope, secretScopeForRawDraftKey(threadKey));
}

/** Call when a card has delivered this value, so the composer stops holding a copy. */
export function forgetDeliveredSecret(threadKey: string, value: string): void {
  keys.forgetValue(secretScopeForRawDraftKey(threadKey), value);
}

export interface VaultChipOutcome {
  readonly ok: boolean;
  readonly vaultRef?: string | undefined;
  readonly errorMessage?: string | undefined;
}

interface VaultOptions {
  readonly description: string;
  /** Shown when the vault already has this name. The person renames the key; a second name is never picked for them. */
  readonly nameTakenMessage?: ((name: string) => string) | undefined;
  readonly onReplacePlaceholder: PlaceholderReplacer;
  readonly isScopeStillActive?: () => boolean;
}

/**
 * Saves one key to the vault. On success the value is forgotten and its placeholder becomes `vault:<name>`.
 * On failure the value stays, so the person can retry, rename or remove it.
 */
export async function vaultIsolatedSecret(
  scopeKey: string,
  chipId: string,
  store: SecretsStorePort,
  options: VaultOptions,
): Promise<VaultChipOutcome> {
  const chip = getIsolatedSecretChips(scopeKey).find((item) => item.id === chipId);
  const value = keys.beginSave(scopeKey, chipId);
  if (!chip || value === null) return { ok: false };
  const fail = (errorMessage: string): VaultChipOutcome => {
    keys.finishSave(scopeKey, chipId, { errorMessage });
    return { ok: false, errorMessage };
  };
  try {
    const result = await store.createSecret({
      name: chip.suggestedName,
      scope: "global",
      description: options.description,
      value,
    });
    if (!result.ok) {
      const taken = result.code === "already_exists" ? options.nameTakenMessage?.(chip.suggestedName) : undefined;
      return fail(taken ?? result.message);
    }
    const vaultRef = `vault:${result.entry?.name ?? chip.suggestedName}`;
    const saved = keys.finishSave(scopeKey, chipId, { savedRef: vaultRef });
    if (saved && (!options.isScopeStillActive || options.isScopeStillActive())) {
      options.onReplacePlaceholder(chip.placeholder, vaultRef);
    }
    return { ok: true, vaultRef };
  } catch (error) {
    return fail(error instanceof Error ? error.message : String(error));
  }
}

/** Saves every undecided key in the scope, one after the other. */
export async function vaultAllIsolatedSecrets(
  scopeKey: string,
  store: SecretsStorePort,
  options: VaultOptions,
): Promise<{ readonly vaultedCount: number; readonly failedCount: number }> {
  let vaultedCount = 0;
  let failedCount = 0;
  for (const chip of getIsolatedSecretChips(scopeKey)) {
    if (chip.status !== "isolated" && chip.status !== "error") continue;
    // A 1Password reference already points at a vault.
    if (chip.ruleId === SECRET_REFERENCE_RULE_ID) continue;
    const outcome = await vaultIsolatedSecret(scopeKey, chip.id, store, options);
    if (outcome.ok) vaultedCount += 1;
    else failedCount += 1;
  }
  return { vaultedCount, failedCount };
}

/** Marks a chip that holds an `op://` reference instead of a value. */
export const SECRET_REFERENCE_RULE_ID = "secret-reference";

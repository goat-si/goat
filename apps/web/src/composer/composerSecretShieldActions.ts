// Saves or holds the keys of a waiting text and then releases it. Kept apart from the bar, so that no value passes through a
// component.
import type { CommandResult } from "@goat2/client";
import type { MachineRef, ThreadId } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { WebTranslationKey } from "../i18n/index.ts";
import { isSecretChipExpired, type SecretChipAttrs } from "./composerSecretRef.ts";
import { findComposerSecrets, isSafeSecretName } from "./composerSecretIsolation.ts";
import { readSite } from "./composerSecretSite.ts";
import { isShieldWaiting, releaseWithChips, shieldedValues, shieldProgress, type SecretShield, type ShieldRelease } from "./composerSecretShield.ts";

/** The form field with the site of a key. The name of the key itself is the field with its name. */
export const siteField = (key: string) => "site:" + key;

/** What the bar says when a key got no reference. The text keeps waiting. */
export interface ShieldProblem {
  readonly key: WebTranslationKey;
  readonly name?: string;
  /** The host's own words, shown instead of the text of the key. */
  readonly message?: string;
  readonly cannotHold?: boolean;
  /** Keys that are saved already. Their names cannot change any more. */
  readonly saved?: ReadonlyArray<string>;
}

type Reference = SecretChipAttrs | ShieldProblem;
const isProblem = (answer: Reference): answer is ShieldProblem => "key" in answer;

/** One key after the other. A key that is saved, or still held for a retry of the hold, keeps its reference. */
async function attachAll(scopeKey: string, shield: SecretShield, insert: ShieldRelease, kind: "save" | "hold", refer: (name: string, value: string) => Promise<Reference>): Promise<ShieldProblem | null> {
  const { chips, requestIds } = shieldProgress(shield.id);
  const stopped = (problem: ShieldProblem) => ({ ...problem, saved: [...chips].flatMap(([name, chip]) => (chip.expiresAt === null ? [name] : [])) });
  try {
    for (const [name, value] of shieldedValues(shield.id)) {
      // The composer closed or moved to another thread meanwhile.
      if (!isShieldWaiting(shield.id)) return null;
      const known = chips.get(name);
      if (known && (known.expiresAt === null || (kind === "hold" && !isSecretChipExpired(known)))) continue;
      if (known) requestIds.delete(name);
      const answer = await refer(name, value);
      if (isProblem(answer)) return stopped(answer);
      chips.set(name, answer);
    }
  } catch {
    return stopped({ key: "composer.shield.failed" });
  }
  return releaseWithChips(scopeKey, shield.id, insert, chips) || !isShieldWaiting(shield.id) ? null : stopped({ key: "composer.shield.failed" });
}

/** machine: where the thread runs. The agent reads the Vault of that machine, so the key is saved there and nowhere else. */
export function saveShieldedKeys(scopeKey: string, shield: SecretShield, insert: ShieldRelease, client: HostClient | null, machine: MachineRef | null, form: FormData, description: string): Promise<ShieldProblem | null> {
  const nameOf = (key: string) => String(form.get(key) ?? "").trim() || key;
  // Checked before anything is saved: the message carries the name, so a key pasted as a name would reach the agent.
  const values = [...shieldedValues(shield.id).values()];
  if (shield.keys.some((key) => !isSafeSecretName(nameOf(key.name), values))) return Promise.resolve({ key: "composer.secretNameInvalid" });
  const siteOf = (key: string) => {
    const typed = String(form.get(siteField(key)) ?? "");
    return findComposerSecrets(typed).length > 0 || values.some((value) => typed.includes(value)) ? null : readSite(typed);
  };
  if (shield.keys.some((key) => siteOf(key.name) === null)) return Promise.resolve({ key: "composer.shield.siteInvalid" });
  const reached = shieldProgress(shield.id);
  if (reached.savedOn !== machine?.nodeId) for (const [name, chip] of reached.chips) if (chip.expiresAt === null) reached.chips.delete(name);
  reached.savedOn = machine?.nodeId;
  return attachAll(scopeKey, shield, insert, "save", async (key, value) => {
    const name = nameOf(key);
    const site = siteOf(key);
    const [{ createHostSecretsStore }, { machineScopedClient }] = await Promise.all([import("../settings/secrets/hostAdapter.ts"), import("../host/machineScopedClient.ts")]);
    const result = await createHostSecretsStore(client && machine ? machineScopedClient(client, machine, new Set(["create_secret"])) : client).createSecret({ name, scope: "global", description, value, ...(site ? { domain: site } : {}) });
    if (!result.ok) return result.code === "already_exists" ? { key: "composer.secretVaultNameTaken", name } : { key: "composer.shield.failed", message: result.message };
    const label = result.entry?.name ?? name;
    return { source: "vault:" + label, label, expiresAt: null };
  });
}

function heldChip(result: CommandResult, label: string): SecretChipAttrs | null {
  const vault = result.ok ? result.value?.vault : undefined;
  return vault?.type === "held" ? { source: vault.heldId, label, expiresAt: vault.expiresAt } : null;
}

export function holdShieldedKeys(scopeKey: string, shield: SecretShield, insert: ShieldRelease, client: HostClient, threadId: ThreadId): Promise<ShieldProblem | null> {
  const { requestIds } = shieldProgress(shield.id);
  return attachAll(scopeKey, shield, insert, "hold", async (key, value) => {
    // One id for each key, so that a retry gets the same answer and never uses up a second place on the host.
    const requestId = requestIds.get(key) ?? crypto.randomUUID();
    requestIds.set(key, requestId);
    const result = await client.holdComposerSecret(threadId, value, requestId);
    const chip = heldChip(result, key);
    if (chip) return chip;
    const reason = result.error?.reason;
    if (reason === "not_available") return { key: "composer.shield.holdUnavailable", cannotHold: true };
    return { key: reason === "store_failed" ? "composer.shield.holdFull" : "composer.shield.failed" };
  });
}

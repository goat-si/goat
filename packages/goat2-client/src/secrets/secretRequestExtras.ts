/**
 * Reads the optional secret fields newer hosts send. Older hosts leave them out, and a value this client
 * does not understand must never look safer than it is.
 */

export type VaultChoiceProvider = "local_vault" | "1password";

export interface SecretVaultChoice {
  readonly id: string;
  readonly name: string;
  readonly origin?: string;
  readonly username?: string;
  readonly provider?: string;
}

export const VAULT_SKIP_REASONS = [
  "idp_blocked",
  "origin_mismatch",
  "insecure_origin",
  "account_choice",
  "vault_locked",
  "other_machine",
  "sandbox_bypass",
  "no_secret",
  "field_kind",
  "agent_script",
] as const;

export type VaultSkipReason = (typeof VAULT_SKIP_REASONS)[number];

export const SECRET_ROUTE_KINDS = [
  "local",
  "direct_encrypted",
  "direct_unpinned_sas",
  "pen_relay_sealed",
  "hub_forwarded_sealed",
  "hub_web_relayed",
  "unverified",
] as const;

export type SecretRouteKind = (typeof SECRET_ROUTE_KINDS)[number];

export interface SecretRouteTrust {
  readonly kind: SecretRouteKind;
  readonly targetMachine: string;
  readonly penLockRequired?: boolean;
  readonly penLockEnabled?: boolean;
  readonly pqNegotiated?: boolean;
  readonly hubName?: string;
  readonly fileTtlSeconds?: number;
}

export interface SecretRequestExtras {
  readonly vaultChoices: ReadonlyArray<SecretVaultChoice>;
  readonly vaultSkip: VaultSkipReason | null;
  readonly previewImageDataUrl: string | null;
}

export const MAX_VAULT_CHOICES = 20;
export const MAX_PREVIEW_DATA_URL_LENGTH = 2 * 1024 * 1024;

const PREVIEW_PREFIXES = [
  "data:image/png;base64,",
  "data:image/jpeg;base64,",
  "data:image/webp;base64,",
] as const;

function isRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function text(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

function flag(value: unknown): boolean | undefined {
  return typeof value === "boolean" ? value : undefined;
}

function isBase64(value: string, from: number): boolean {
  if (from >= value.length) return false;
  for (let index = from; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    const letter = (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
    const digit = code >= 48 && code <= 57;
    if (!letter && !digit && code !== 43 && code !== 47 && code !== 61) return false;
  }
  return true;
}

function readPreview(value: unknown): string | null {
  if (typeof value !== "string" || value.length > MAX_PREVIEW_DATA_URL_LENGTH) return null;
  const prefix = PREVIEW_PREFIXES.find((candidate) => value.startsWith(candidate));
  return prefix && isBase64(value, prefix.length) ? value : null;
}

function readChoice(value: unknown): SecretVaultChoice | null {
  if (!isRecord(value)) return null;
  const id = text(value.id);
  const name = text(value.name);
  if (!id || !name) return null;
  const origin = text(value.origin);
  const username = text(value.username);
  const provider = text(value.provider);
  // Only these fields are copied, so a host mistake cannot carry a value into the page.
  return {
    id,
    name,
    ...(origin ? { origin } : {}),
    ...(username ? { username } : {}),
    ...(provider ? { provider } : {}),
  };
}

export function readSecretRequestExtras(value: unknown): SecretRequestExtras {
  const source = isRecord(value) ? value : {};
  const choices: SecretVaultChoice[] = [];
  if (Array.isArray(source.vaultChoices)) {
    for (const raw of source.vaultChoices) {
      if (choices.length >= MAX_VAULT_CHOICES) break;
      const choice = readChoice(raw);
      if (choice && !choices.some((item) => item.id === choice.id)) choices.push(choice);
    }
  }
  const vaultSkip = VAULT_SKIP_REASONS.find((reason) => reason === source.vaultSkip) ?? null;
  return {
    // Without its sandbox the host refuses every saved item, even one the person picks.
    vaultChoices: vaultSkip === "sandbox_bypass" ? [] : choices,
    vaultSkip,
    previewImageDataUrl: readPreview(source.previewImageDataUrl),
  };
}

/**
 * Null means the host sent nothing (an older host). A route that is present but not understood reads as
 * `unverified`, which locks the input.
 */
export function readSecretRouteTrust(value: unknown, fallbackMachine: string): SecretRouteTrust | null {
  if (value === undefined || value === null) return null;
  if (!isRecord(value)) return { kind: "unverified", targetMachine: fallbackMachine };
  const penLockRequired = flag(value.penLockRequired);
  const penLockEnabled = flag(value.penLockEnabled);
  const pqNegotiated = flag(value.pqNegotiated);
  const hubName = text(value.hubName);
  const ttl = value.fileTtlSeconds;
  return {
    kind: SECRET_ROUTE_KINDS.find((kind) => kind === value.kind) ?? "unverified",
    targetMachine: text(value.targetMachine) ?? fallbackMachine,
    ...(penLockRequired !== undefined ? { penLockRequired } : {}),
    ...(penLockEnabled !== undefined ? { penLockEnabled } : {}),
    ...(pqNegotiated !== undefined ? { pqNegotiated } : {}),
    ...(hubName ? { hubName } : {}),
    ...(typeof ttl === "number" && Number.isFinite(ttl) && ttl > 0 ? { fileTtlSeconds: ttl } : {}),
  };
}

/** The answer for a saved item: a pointer the host resolves. It never holds a value. */
export function vaultChoiceAnswer(choice: SecretVaultChoice): {
  readonly type: "reference";
  readonly reference: { readonly provider: string; readonly reference: string };
} {
  return {
    type: "reference",
    reference: { provider: choice.provider ?? "local_vault", reference: choice.id },
  };
}

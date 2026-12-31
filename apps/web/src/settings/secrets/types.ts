import "../../i18n/groups/settings.ts";
import { t, type WebLocale } from "../../i18n/index.ts";
import { uiDateTimeFormat } from "../../uiDateTime.ts";
import type { SecretMetadataPatch, VaultAgentAccessPolicy, VaultItemKind } from "@goat2/contracts-rs";

export type SecretScope = "global" | "project" | "provider" | "mcp" | "webhook";
/** The groups of the Vault page. A login that also makes sign-in codes is in two of them. */
export const VAULT_CATEGORIES = ["all", "login", "card", "apiKey", "totp", "other"] as const;
export type VaultCategory = (typeof VAULT_CATEGORIES)[number];
export type SecretSourceKind = "local_vault" | "secret_reference";

export const SECRET_SCOPES: readonly SecretScope[] = [
  "global",
  "project",
  "provider",
  "mcp",
  "webhook",
];

/** Fixed visual mask rendered for stored secrets. Raw values never enter UI state. */
export const MASKED_SECRET_DISPLAY = "••••••••••••";

/** Omit raw secret bytes so neither list state nor the DOM can expose stored values. */
export interface SecretEntry {
  readonly id: string;
  readonly name: string;
  readonly scope: SecretScope;
  readonly domain?: string | null;
  readonly projectTitle?: string | null;
  readonly description?: string | null;
  readonly source: SecretSourceKind;
  readonly providerHint?: string | null;
  readonly createdAt: string;
  readonly rotatedAt?: string | null;
  readonly lastUsedAt?: string | null;
  /** Absent for a plain value that nobody gave a kind or a rule. */
  readonly itemKind?: VaultItemKind;
  readonly agentAccess?: VaultAgentAccessPolicy;
  readonly allowedHosts?: readonly string[];
  readonly hasTotp?: boolean;
}

export interface CreateSecretInput {
  readonly name: string;
  readonly scope: SecretScope;
  readonly domain?: string;
  readonly description?: string;
  readonly value: string;
}

export interface RotateSecretInput {
  readonly id: string;
  readonly value: string;
}

export type SecretsListResult =
  | { readonly ok: true; readonly secrets: readonly SecretEntry[] }
  | {
      readonly ok: false;
      readonly kind: "unavailable" | "disconnected" | "error";
      readonly message?: string;
    };

export type SecretsMutationResult<T = void> =
  | { readonly ok: true; readonly entry?: T }
  | {
      readonly ok: false;
      readonly message: string;
      readonly code?: "already_exists" | "invalid_name" | "unavailable" | "error";
    };

export interface SecretsStorePort {
  listSecrets(): Promise<SecretsListResult>;
  createSecret(input: CreateSecretInput): Promise<SecretsMutationResult<SecretEntry>>;
  rotateSecret(input: RotateSecretInput): Promise<SecretsMutationResult<SecretEntry>>;
  revokeSecret(id: string): Promise<SecretsMutationResult>;
  updateSecret(id: string, patch: SecretMetadataPatch): Promise<SecretsMutationResult<SecretEntry>>;
}

export type SecretNameValidationError =
  | "empty"
  | "path_separator"
  | "control_char"
  | "reserved_segment"
  | "too_long";

export const MAX_SECRET_NAME_LENGTH = 128;

/** Mirror host limits on name length, path separators, control characters and reserved `.` or `..` segments. */
export function validateSecretName(raw: string): SecretNameValidationError | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return "empty";
  if (trimmed.length > MAX_SECRET_NAME_LENGTH) return "too_long";
  if (trimmed.includes("/") || trimmed.includes("\\")) return "path_separator";
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return "control_char";
  }
  if (trimmed === "." || trimmed === "..") return "reserved_segment";
  return null;
}

export function validateSecretDomain(raw: string): boolean {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return true;
  if (trimmed.length > 255) return false;
  return !/\s/.test(trimmed);
}

const CATEGORY_OF_KIND: Readonly<Record<string, VaultCategory>> = {
  login: "login",
  payment_card: "card",
  api_key: "apiKey",
  totp_only: "totp",
};

export function isInCategory(entry: SecretEntry, category: VaultCategory): boolean {
  if (category === "all") return true;
  if (category === "totp" && entry.hasTotp) return true;
  return (CATEGORY_OF_KIND[entry.itemKind ?? ""] ?? "other") === category;
}

export function filterSecrets(
  secrets: readonly SecretEntry[],
  category: VaultCategory,
  query: string,
  scopeNames: Readonly<Record<SecretScope, string>>,
): readonly SecretEntry[] {
  const wanted = query.trim().toLowerCase();
  return secrets.filter((entry) => {
    if (!isInCategory(entry, category)) return false;
    const { name, domain, projectTitle, description, providerHint, scope, allowedHosts = [] } = entry;
    return [name, domain, projectTitle, description, providerHint, scopeNames[scope], ...allowedHosts].join(" ").toLowerCase().includes(wanted);
  });
}

export function formatSecretTimestamp(iso: string | null | undefined, locale: WebLocale): string {
  if (!iso) return t("settings.secrets.never", undefined, locale);
  const parsed = new Date(iso);
  if (Number.isNaN(parsed.getTime())) return iso;
  try {
    return uiDateTimeFormat({
      year: "numeric",
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    }, locale).format(parsed);
  } catch {
    return iso;
  }
}

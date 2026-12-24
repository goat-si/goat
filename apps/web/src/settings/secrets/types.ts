import "../../i18n/groups/settings.ts";
import { t, type WebLocale } from "../../i18n/index.ts";
import { uiDateTimeFormat } from "../../uiDateTime.ts";

export type SecretScope = "global" | "project" | "provider" | "mcp" | "webhook";
export type SecretScopeFilter = "all" | SecretScope;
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

/**
 * Metadata-only secret descriptor. Structurally omits raw secret bytes so UI list
 * state and DOM nodes can never hold or reveal stored values.
 */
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
}

export type SecretNameValidationError =
  | "empty"
  | "path_separator"
  | "control_char"
  | "reserved_segment"
  | "too_long";

export const MAX_SECRET_NAME_LENGTH = 128;

/**
 * Client-side validation mirroring the host secret store name rules:
 * non-empty, no path separators (`/` or `\`), no NUL/control characters, and no `.`/`..` segments.
 */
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

export function filterSecrets(
  secrets: readonly SecretEntry[],
  scopeFilter: SecretScopeFilter,
  query: string,
): readonly SecretEntry[] {
  const normalizedQuery = query.trim().toLowerCase();
  return secrets.filter((entry) => {
    if (scopeFilter !== "all" && entry.scope !== scopeFilter) return false;
    if (normalizedQuery.length === 0) return true;
    const haystack = [
      entry.name,
      entry.domain ?? "",
      entry.projectTitle ?? "",
      entry.description ?? "",
      entry.providerHint ?? "",
      entry.scope,
    ]
      .join(" ")
      .toLowerCase();
    return haystack.includes(normalizedQuery);
  });
}

export function countSecretsByScope(
  secrets: readonly SecretEntry[],
): Readonly<Record<SecretScopeFilter, number>> {
  const counts: Record<SecretScopeFilter, number> = {
    all: secrets.length,
    global: 0,
    project: 0,
    provider: 0,
    mcp: 0,
    webhook: 0,
  };
  for (const entry of secrets) {
    counts[entry.scope] += 1;
  }
  return counts;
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

// What the Vault page asks the host beside the list. Always through `command`: the client of another machine's page refuses it there,
// while the named methods of the client would read the Vault of this host.
import "../../i18n/groups/settings.ts";
import type { VaultAuditEntry } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { CommandBody } from "../../host/wire.ts";
import { webT, type WebTranslationKey } from "../../i18n/index.ts";
import { isRecord } from "~/lib/records.ts";

export type VaultRead<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly message: string };

export interface ActivityPage {
  readonly entries: readonly VaultAuditEntry[];
  readonly nextCursor: string | null;
}

async function ask<T>(client: HostClient | null, body: CommandBody, failed: WebTranslationKey, take: (reply: Record<string, unknown>) => T | null): Promise<VaultRead<T>> {
  if (!client || client.getSnapshot().connection !== "open") return { ok: false, message: webT("settings.secrets.error.notConnected") };
  // The host writes a request for a code down, so after a timeout nobody knows whether it did.
  const result = await client.command(body, undefined, { readOnly: body.type === "list_vault_audit" }).catch(() => null);
  if (!result?.ok) return { ok: false, message: result?.error?.message ?? webT(failed) };
  const reply: unknown = result.value?.vault;
  const value = isRecord(reply) ? take(reply) : null;
  return value === null ? { ok: false, message: webT(failed) } : { ok: true, value };
}

export const readActivity = (client: HostClient | null, cursor: string | null) =>
  ask<ActivityPage>(client, { type: "list_vault_audit", ...(cursor ? { cursor } : {}) }, "settings.secrets.error.activityFailed", (reply) => {
    if (reply.type !== "audit" || !Array.isArray(reply.entries)) return null;
    return { entries: reply.entries as VaultAuditEntry[], nextCursor: typeof reply.nextCursor === "string" ? reply.nextCursor : null };
  });

/** The host writes every call into the activity, so ask only when a person wants to see the code. */
export const readCode = (client: HostClient | null, id: string) =>
  ask<{ readonly code: string; readonly until: number }>(client, { type: "vault_totp_code", id }, "settings.secrets.error.codeFailed", (reply) => {
    const until = typeof reply.expiresAt === "string" ? Date.parse(reply.expiresAt) : Number.NaN;
    return reply.type === "totp_code" && typeof reply.code === "string" && !Number.isNaN(until) ? { code: reply.code, until } : null;
  });

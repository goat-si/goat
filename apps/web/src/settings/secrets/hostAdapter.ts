import "../../i18n/groups/settings.ts";
import type { HostClient } from "../../host/client.ts";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import { webT, type WebTranslationKey } from "../../i18n/index.ts";
import {
  SECRET_SCOPES,
  type SecretEntry,
  type SecretScope,
  type SecretSourceKind,
  type SecretsListResult,
  type SecretsMutationResult,
  type SecretsStorePort,
} from "./types.ts";
import { isRecord } from "~/lib/records.ts";

const VALID_SCOPES: ReadonlySet<string> = new Set<string>(SECRET_SCOPES);

function asCommandPayload(value: unknown): Record<string, unknown> | null {
  return isRecord(value) ? value : null;
}

function asOptionalString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

function parseScope(value: unknown): SecretScope {
  return typeof value === "string" && VALID_SCOPES.has(value) ? (value as SecretScope) : "global";
}

function parseSource(value: unknown): SecretSourceKind {
  return value === "secret_reference" || value === "reference" ? "secret_reference" : "local_vault";
}

/** Pick metadata fields explicitly so raw secret values never enter UI state. */
function parseSecretEntry(raw: unknown): SecretEntry | null {
  if (!isRecord(raw)) return null;
  const id = asOptionalString(raw.id) ?? asOptionalString(raw.name);
  const name = asOptionalString(raw.name) ?? id;
  if (!id || !name) return null;
  return {
    id,
    name,
    scope: parseScope(raw.scope),
    domain: asOptionalString(raw.domain),
    projectTitle: asOptionalString(raw.projectTitle),
    description: asOptionalString(raw.description),
    source: parseSource(raw.source),
    providerHint: asOptionalString(raw.providerHint),
    createdAt: asOptionalString(raw.createdAt) ?? new Date(0).toISOString(),
    rotatedAt: asOptionalString(raw.rotatedAt),
    lastUsedAt: asOptionalString(raw.lastUsedAt),
    ...parseVaultSummary(raw.vault),
  };
}

function parseVaultSummary(raw: unknown): Pick<SecretEntry, "itemKind" | "agentAccess" | "allowedHosts" | "hasTotp"> {
  if (!isRecord(raw)) return {};
  const itemKind = asOptionalString(raw.itemKind);
  const agentAccess = asOptionalString(raw.agentAccess);
  const allowedHosts = Array.isArray(raw.allowedHosts) ? raw.allowedHosts.filter((host) => typeof host === "string") : [];
  return {
    ...(itemKind ? { itemKind } : {}),
    ...(agentAccess ? { agentAccess } : {}),
    ...(allowedHosts.length > 0 ? { allowedHosts } : {}),
    ...(raw.hasTotp === true ? { hasTotp: true } : {}),
  };
}

const CAPABILITY_PROBE_TIMEOUT_MS = 1_200;

function isUnsupportedCommand(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  const message = result.error?.message ?? "";
  return (
    code === "bad_frame" ||
    code === "unsupported" ||
    reason === "unsupported" ||
    reason === "unsupported_command" ||
    reason === "not_available" ||
    reason === "bad_frame" ||
    /not a valid [a-z0-9_]+ frame/i.test(message) ||
    /unsupported command/i.test(message) ||
    /unknown command/i.test(message)
  );
}

function isDisconnectedResult(result: CommandResult): boolean {
  const reason = result.error?.reason ?? "";
  return reason === "not_connected" || reason === "disconnected";
}

/** Require host_status.secrets before sending commands that older hosts may never answer. */
function probeHostSecretsSupport(client: HostClient): Promise<boolean> {
  const maybeWatch = (
    client as unknown as {
      watchHostStatus?: (cb: (status: Record<string, unknown> | null) => void) => () => void;
    }
  ).watchHostStatus;
  if (typeof maybeWatch !== "function") {
    return Promise.resolve(true);
  }
  return new Promise<boolean>((resolve) => {
    let settled = false;
    let unsubscribe: (() => void) | null = null;
    const finish = (supported: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (unsubscribe) {
        const stop = unsubscribe;
        unsubscribe = null;
        stop();
      }
      resolve(supported);
    };
    const timer = setTimeout(() => finish(false), CAPABILITY_PROBE_TIMEOUT_MS);
    try {
      unsubscribe = maybeWatch.call(client, (status) => {
        if (status === null) return;
        finish(status.secrets === true);
      });
      if (settled && unsubscribe) {
        const stop = unsubscribe;
        unsubscribe = null;
        stop();
      }
    } catch {
      finish(false);
    }
  });
}

function sendSecretCommand(
  client: HostClient,
  payload: Readonly<Record<string, unknown>>,
): Promise<CommandResult> {
  return client.command(payload as unknown as CommandBody);
}

/** Changes one entry. The entry is missing when the host's answer does not name one. */
async function changeSecret(
  client: HostClient | null,
  payload: Readonly<Record<string, unknown>>,
  failed: WebTranslationKey,
): Promise<SecretsMutationResult<SecretEntry>> {
  if (!client || client.getSnapshot().connection !== "open") {
    return { ok: false, message: webT("settings.secrets.error.notConnected"), code: "unavailable" };
  }
  if (!(await probeHostSecretsSupport(client))) {
    return { ok: false, message: webT("settings.secrets.error.unavailable"), code: "unavailable" };
  }
  const result = await sendSecretCommand(client, payload);
  if (!result.ok) {
    const taken = result.error?.reason === "already_exists";
    const code = isUnsupportedCommand(result) ? "unavailable" : taken ? "already_exists" : "error";
    return { ok: false, message: result.error?.message ?? webT(failed), code };
  }
  const entry = parseSecretEntry(asCommandPayload(result.value)?.secret);
  return entry ? { ok: true, entry } : { ok: true };
}

/** Report unavailable immediately when the host lacks secrets support. */
export function createHostSecretsStore(client: HostClient | null): SecretsStorePort {
  return {
    async listSecrets(): Promise<SecretsListResult> {
      if (!client) {
        return { ok: false, kind: "disconnected" };
      }
      if (client.getSnapshot().connection !== "open") {
        return { ok: false, kind: "disconnected" };
      }
      if (!(await probeHostSecretsSupport(client))) {
        return { ok: false, kind: "unavailable" };
      }
      const result = await sendSecretCommand(client, { type: "list_secrets" });
      if (!result.ok) {
        if (isDisconnectedResult(result)) return { ok: false, kind: "disconnected" };
        if (isUnsupportedCommand(result)) {
          return {
            ok: false,
            kind: "unavailable",
            ...(result.error?.message ? { message: result.error.message } : {}),
          };
        }
        return {
          ok: false,
          kind: "error",
          ...(result.error?.message ? { message: result.error.message } : {}),
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const rawList = valueRecord && Array.isArray(valueRecord.secrets) ? valueRecord.secrets : null;
      if (!rawList) {
        return { ok: false, kind: "unavailable" };
      }
      const secrets: SecretEntry[] = [];
      for (const item of rawList) {
        const parsed = parseSecretEntry(item);
        if (parsed) secrets.push(parsed);
      }
      return { ok: true, secrets };
    },

    async createSecret(input) {
      const { name, scope, domain, description, value } = input;
      const result = await changeSecret(
        client,
        { type: "create_secret", name, scope, ...(domain ? { domain } : {}), ...(description ? { description } : {}), value },
        "settings.secrets.error.saveFailed",
      );
      if (!result.ok || result.entry) return result;
      return { ok: false, message: webT("settings.secrets.error.unexpectedPayload"), code: "error" };
    },

    rotateSecret: ({ id, value }) => changeSecret(client, { type: "rotate_secret", id, value }, "settings.secrets.error.rotateFailed"),

    async revokeSecret(id) {
      const result = await changeSecret(client, { type: "revoke_secret", id }, "settings.secrets.error.revokeFailed");
      return result.ok ? { ok: true } : result;
    },

    updateSecret: (id, patch) => changeSecret(client, { type: "update_secret_metadata", id, patch }, "settings.secrets.error.updateFailed"),
  };
}

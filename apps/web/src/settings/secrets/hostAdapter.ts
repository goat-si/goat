import type { HostClient } from "../../host/client.ts";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import { webT } from "../../i18n/index.ts";
import {
  SECRET_SCOPES,
  type CreateSecretInput,
  type RotateSecretInput,
  type SecretEntry,
  type SecretScope,
  type SecretSourceKind,
  type SecretsListResult,
  type SecretsMutationResult,
  type SecretsStorePort,
} from "./types.ts";

const VALID_SCOPES: ReadonlySet<string> = new Set<string>(SECRET_SCOPES);

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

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

/**
 * Parses a metadata-only secret record from a host command reply.
 * Explicitly picks non-secret metadata fields so raw values can never enter UI state.
 */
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

/**
 * Capability gate: secrets WS commands (`list_secrets`, `create_secret`, `rotate_secret`,
 * `revoke_secret`) are enabled only when the connected host advertises `secrets: true` in
 * `host_status`. Hosts without that capability flag degrade immediately without receiving
 * unsupported frames.
 */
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

/**
 * Host-backed SecretsStorePort adapter.
 * Probes host_status capability before dispatching secrets metadata commands so
 * older hosts degrade immediately to an honest unavailable state without sending
 * unsupported frames or hanging.
 */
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

    async createSecret(input: CreateSecretInput): Promise<SecretsMutationResult<SecretEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.secrets.error.notConnected"), code: "unavailable" };
      }
      if (!(await probeHostSecretsSupport(client))) {
        return {
          ok: false,
          message: webT("settings.secrets.error.unavailable"),
          code: "unavailable",
        };
      }
      const result = await sendSecretCommand(client, {
        type: "create_secret",
        name: input.name,
        scope: input.scope,
        ...(input.domain ? { domain: input.domain } : {}),
        ...(input.description ? { description: input.description } : {}),
        value: input.value,
      });
      if (!result.ok) {
        const code = isUnsupportedCommand(result)
          ? "unavailable"
          : result.error?.reason === "already_exists"
            ? "already_exists"
            : "error";
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.secrets.error.saveFailed"),
          code,
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const parsed = valueRecord ? parseSecretEntry(valueRecord.secret) : null;
      if (!parsed) {
        return { ok: false, message: webT("settings.secrets.error.unexpectedPayload"), code: "error" };
      }
      return { ok: true, entry: parsed };
    },

    async rotateSecret(input: RotateSecretInput): Promise<SecretsMutationResult<SecretEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.secrets.error.notConnected"), code: "unavailable" };
      }
      if (!(await probeHostSecretsSupport(client))) {
        return {
          ok: false,
          message: webT("settings.secrets.error.unavailable"),
          code: "unavailable",
        };
      }
      const result = await sendSecretCommand(client, {
        type: "rotate_secret",
        id: input.id,
        value: input.value,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.secrets.error.rotateFailed"),
          code: isUnsupportedCommand(result) ? "unavailable" : "error",
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const parsed = valueRecord ? parseSecretEntry(valueRecord.secret) : null;
      return parsed ? { ok: true, entry: parsed } : { ok: true };
    },

    async revokeSecret(id: string): Promise<SecretsMutationResult> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.secrets.error.notConnected"), code: "unavailable" };
      }
      if (!(await probeHostSecretsSupport(client))) {
        return {
          ok: false,
          message: webT("settings.secrets.error.unavailable"),
          code: "unavailable",
        };
      }
      const result = await sendSecretCommand(client, {
        type: "revoke_secret",
        id,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.secrets.error.revokeFailed"),
          code: isUnsupportedCommand(result) ? "unavailable" : "error",
        };
      }
      return { ok: true };
    },
  };
}

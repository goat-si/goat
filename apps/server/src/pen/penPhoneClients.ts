// @effect-diagnostics nodeBuiltinImport:off -- Pen phone helpers hash device IDs and locate the pen executable.
import * as NodeCrypto from "node:crypto";
import * as NodePath from "node:path";

import {
  AuthOrchestrationReadScope,
  AuthSessionId,
  AuthStandardClientScopes,
  type AuthEnvironmentScope,
  type ServerPenClientEndpoint,
} from "@goat/contracts";
import { normalizeRelayOrigin } from "@goat/pen-protocol/client/pairing";
import { base32, isNodeId } from "@goat/pen-protocol/identity";
import { decodeKey32 } from "@goat/pen-protocol/service";
import * as Data from "effect/Data";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import type * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";

export const PEN_PHONE_CLIENTS_SECRET = "pen-phone-clients-v1";
/** Matches Pen daemon's 8-client limit (CONTRACT.md "Ops on the registration"). */
export const MAX_PEN_PHONE_CLIENTS = 8;
export const PEN_DAEMON_MAX_CLIENTS = MAX_PEN_PHONE_CLIENTS;
export const PAIR_INVITE_TTL = Duration.minutes(5);
export const PAIR_RESULT_HOLD = Duration.seconds(25);
export const REGISTRATION_RETRY_DELAY = Duration.seconds(5);
const MAX_LABEL_LENGTH = 80;

export type PenPhoneClientPrincipalKind = "person" | "proxied_person";

export interface PersistedPhoneClient {
  readonly id: string;
  readonly noisePub: string;
  readonly label: string;
  readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
  readonly principalKind: PenPhoneClientPrincipalKind;
  readonly enrolledBySessionId: AuthSessionId | null;
  readonly createdAt: string;
}

export type PenPhoneClientSummary = PersistedPhoneClient;

export interface EnrollPenClientResult {
  readonly deviceId: string;
  readonly nodeId: string;
  readonly serverNoisePub: string;
  readonly relays: ReadonlyArray<string>;
}

export interface IssuedPenClientSession {
  readonly token: string;
  readonly expiresAt: string;
  readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
  readonly environmentId: string;
  readonly label: string;
}

export interface MintedPairInvite {
  readonly inviteId: string;
  readonly expiresAt: string;
  readonly expiresAtSeconds: number;
  readonly nodeId: string;
  readonly serverNoisePub: string;
  readonly relays: ReadonlyArray<string>;
  readonly pairUrl: string;
}

export type SubmitPairResponse =
  | { readonly status: 202 }
  | { readonly status: 409; readonly reason: string };

export type PairResultResponse =
  | { readonly status: 204 }
  | {
      readonly status: 200;
      readonly deviceId: string;
      readonly environmentId: string;
      readonly label: string;
    }
  | { readonly status: 409; readonly reason: string };

export class PenPhoneError extends Data.TaggedError("PenPhoneError")<{
  readonly code:
    | "invalid_request"
    | "unavailable"
    | "conflict"
    | "clients_full"
    | "not_found"
    | "forbidden";
  readonly message: string;
}> {}

export const nodeIdOf = (keyBytes: Uint8Array): string =>
  base32(NodeCrypto.createHash("sha256").update(keyBytes).digest().subarray(0, 16));

export const cleanLabel = (raw: string | undefined): string => {
  const trimmed = (raw ?? "").trim();
  return trimmed.length > 0 ? trimmed.slice(0, MAX_LABEL_LENGTH) : "Mobile";
};

export const safeEqual = (left: string, right: string): boolean => {
  const a = Buffer.from(left, "utf8");
  const b = Buffer.from(right, "utf8");
  return a.length === b.length && NodeCrypto.timingSafeEqual(a, b);
};

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const isStandardClientScope = (value: unknown): value is AuthEnvironmentScope =>
  typeof value === "string" && (AuthStandardClientScopes as ReadonlyArray<string>).includes(value);

export const normalizeClientScopes = (
  scopes: ReadonlyArray<unknown>,
): ReadonlyArray<AuthEnvironmentScope> => {
  const deduped: Array<AuthEnvironmentScope> = [];
  for (const scope of scopes) {
    if (isStandardClientScope(scope) && !deduped.includes(scope)) {
      deduped.push(scope);
    }
  }
  return deduped;
};

export const parsePersistedClients = (raw: Uint8Array): Array<PersistedPhoneClient> => {
  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(raw));
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const seenKeys = new Set<string>();
  const seenIds = new Set<string>();
  const valid: Array<PersistedPhoneClient> = [];
  for (const item of parsed) {
    if (!isPlainObject(item)) continue;
    const { id, noisePub, label, createdAt, scopes, principalKind, enrolledBySessionId } = item;
    if (
      typeof id !== "string" ||
      !isNodeId(id) ||
      typeof noisePub !== "string" ||
      decodeKey32(noisePub) === null ||
      typeof label !== "string" ||
      typeof createdAt !== "string"
    ) {
      continue;
    }
    if (seenKeys.has(noisePub) || seenIds.has(id)) continue;
    seenKeys.add(noisePub);
    seenIds.add(id);
    // Backward-compatible decoding defaults to minimal read-only + proxied_person, never escalating.
    const parsedScopes = Array.isArray(scopes) ? normalizeClientScopes(scopes) : [];
    const normalizedScopes: ReadonlyArray<AuthEnvironmentScope> =
      parsedScopes.length > 0 ? parsedScopes : [AuthOrchestrationReadScope];
    const normalizedPrincipalKind: PenPhoneClientPrincipalKind =
      principalKind === "person" || principalKind === "proxied_person"
        ? principalKind
        : "proxied_person";
    const normalizedEnrolledBySessionId =
      typeof enrolledBySessionId === "string" && enrolledBySessionId.trim().length > 0
        ? AuthSessionId.make(enrolledBySessionId)
        : null;
    valid.push({
      id,
      noisePub,
      label: cleanLabel(label),
      scopes: normalizedScopes,
      principalKind: normalizedPrincipalKind,
      enrolledBySessionId: normalizedEnrolledBySessionId,
      createdAt,
    });
  }
  return valid.slice(-MAX_PEN_PHONE_CLIENTS);
};

export const encodePersistedClients = (clients: ReadonlyArray<PersistedPhoneClient>): Uint8Array =>
  new TextEncoder().encode(JSON.stringify(clients));

export const sameEndpoint = (
  left: ServerPenClientEndpoint | undefined,
  right: ServerPenClientEndpoint | undefined,
): boolean => {
  if (left === right) return true;
  if (left === undefined || right === undefined) return false;
  return (
    left.nodeId === right.nodeId &&
    left.serverNoisePub === right.serverNoisePub &&
    left.relays.length === right.relays.length &&
    left.relays.every((relay, index) => relay === right.relays[index])
  );
};

export const resolveSnapshotRelays = (
  relays: ReadonlyArray<{ readonly url: string }> | undefined,
): ReadonlyArray<string> => {
  const normalized: Array<string> = [];
  for (const entry of relays ?? []) {
    const origin = normalizeRelayOrigin(entry.url);
    if (origin !== null && !normalized.includes(origin)) {
      normalized.push(origin);
      if (normalized.length >= 8) break;
    }
  }
  return normalized;
};

export const findPenExecutable = Effect.fn("PenPhoneRuntime.findPenExecutable")(function* (input: {
  readonly fileSystem: FileSystem.FileSystem;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly homeDirectory: string;
  readonly platform?: NodeJS.Platform;
}) {
  const pathEnv = input.env.PATH ?? "";
  const dirs = [
    ...pathEnv.split(NodePath.delimiter).filter((dir) => dir.length > 0),
    NodePath.join(input.homeDirectory, ".local", "bin"),
    "/opt/homebrew/bin",
    "/usr/local/bin",
  ];
  const names = input.platform === "win32" ? ["pen.exe", "pen"] : ["pen"];
  const checked = new Set<string>();
  for (const dir of dirs) {
    for (const name of names) {
      const candidate = NodePath.join(dir, name);
      if (checked.has(candidate)) continue;
      checked.add(candidate);
      const info = yield* input.fileSystem.stat(candidate).pipe(Effect.option);
      if (Option.isNone(info) || info.value.type !== "File") continue;
      if (input.platform !== "win32" && (info.value.mode & 0o111) === 0) continue;
      const ok = yield* input.fileSystem.access(candidate, { ok: true }).pipe(
        Effect.as(true),
        Effect.orElseSucceed(() => false),
      );
      if (ok) return candidate;
    }
  }
  return undefined;
});

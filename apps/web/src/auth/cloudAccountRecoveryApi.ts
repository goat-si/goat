// Local host routes for recovering an account on a new computer (issue #7089): denied computers, replacing a computer in
// one step and resetting the account's fleet. Every refusal is an AccountHttpError with the host's status and code. An
// older host answers 404 (isRouteMissing), and each caller then hides what it cannot offer.
import { authHeaders } from "../host/authHeaders.ts";
import type { FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import { asNonEmptyString as asString, asRecord } from "~/lib/records.ts";
import {
  AccountHttpError,
  parseLoginStart,
  readErrorDetails,
  type FetchLike,
} from "./cloudAccountApi.ts";
import {
  asNullableNumber,
  parseCloudAccountStatus,
  type CloudAccountStatusPayload,
  type CloudAuthProvider,
  type CloudLoginStartPayload,
} from "./cloudAccountCodec.ts";
import { webT } from "../i18n/index.ts";

/** What the person types to reset the fleet; the host and the login service ask for exactly this. */
export const FLEET_RESET_CONFIRM_PHRASE = "RESET FLEET";
const FLEET_RESET_INTENT = "fleet_reset";

export type ReplacePhase =
  | "armed"
  | "enrolling_hub"
  | "replicating_copy"
  | "switching_hub"
  | "completed"
  | "failed"
  | "cancelled";

export interface ReplaceStatus {
  readonly active: boolean;
  readonly phase: ReplacePhase | null;
  readonly targetNodeId: string | null;
  readonly currentHubNodeId: string | null;
  readonly replacingNodeId: string | null;
  readonly canRetirePrevious: boolean;
  readonly error: string | null;
}

export interface ArmReplaceInput {
  readonly preferMakeHub: boolean;
  readonly replacingNodeId?: string;
  readonly expectedPreviousHubNodeId?: string;
}

export interface DeniedJoin {
  readonly id: string;
  readonly fingerprint: string;
  readonly name: string;
  readonly deniedUntilMs: number;
  readonly strikes: number;
}

export interface FleetResetInput {
  readonly provider: CloudAuthProvider;
  readonly deviceCode: string;
  readonly recoveryCode?: string;
  readonly loginUrl?: string;
  readonly expiresIn?: number;
}

const PHASES: ReadonlySet<string> = new Set<ReplacePhase>([
  "armed",
  "enrolling_hub",
  "replicating_copy",
  "switching_hub",
  "completed",
  "failed",
  "cancelled",
]);

export function isRouteMissing(err: unknown): boolean {
  return err instanceof AccountHttpError && err.status === 404;
}

async function call(
  config: FleetHostHttpConfig,
  path: string,
  fetchImpl: FetchLike,
  body?: unknown,
  signal?: AbortSignal,
): Promise<unknown> {
  const post = body !== undefined;
  const res = await fetchImpl(config.baseUrl + path, {
    method: post ? "POST" : "GET",
    cache: "no-store",
    headers: authHeaders(config.token, post),
    ...(post ? { body: JSON.stringify(body) } : {}),
    ...(signal ? { signal } : {}),
  });
  if (!res.ok) {
    const details = await readErrorDetails(res, webT("appError.requestFailedStatus", { status: res.status }));
    throw new AccountHttpError(details.message, res.status, details.code);
  }
  return res.json();
}

export function parseReplaceStatus(raw: unknown): ReplaceStatus | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const phase = asString(rec.phase);
  return {
    active: rec.active === true,
    phase: phase !== null && PHASES.has(phase) ? (phase as ReplacePhase) : null,
    targetNodeId: asString(rec.targetNodeId),
    currentHubNodeId: asString(rec.currentHubNodeId),
    replacingNodeId: asString(rec.replacingNodeId),
    canRetirePrevious: rec.canRetirePrevious === true,
    error: asString(rec.error),
  };
}

function replaceStatusOf(raw: unknown): ReplaceStatus {
  const parsed = parseReplaceStatus(raw);
  if (!parsed) throw new Error("malformed replacement status");
  return parsed;
}

export async function fetchReplaceStatus(config: FleetHostHttpConfig, fetchImpl: FetchLike): Promise<ReplaceStatus> {
  return replaceStatusOf(await call(config, "/api/account/replace-device/status", fetchImpl));
}

export async function armReplaceDevice(
  config: FleetHostHttpConfig,
  input: ArmReplaceInput,
  fetchImpl: FetchLike,
): Promise<ReplaceStatus> {
  return replaceStatusOf(await call(config, "/api/account/replace-device/arm", fetchImpl, input));
}

export async function cancelReplaceDevice(config: FleetHostHttpConfig, fetchImpl: FetchLike): Promise<ReplaceStatus> {
  return replaceStatusOf(await call(config, "/api/account/replace-device/cancel", fetchImpl, {}));
}

export async function fetchDeniedJoins(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike,
): Promise<ReadonlyArray<DeniedJoin>> {
  const rec = asRecord(await call(config, "/api/account/denied", fetchImpl));
  const list: unknown[] = Array.isArray(rec?.denied) ? rec.denied : [];
  const out: DeniedJoin[] = [];
  for (const item of list) {
    const entry = asRecord(item);
    const id = asString(entry?.id);
    const deniedUntilMs = asNullableNumber(entry?.deniedUntilMs);
    if (id === null || deniedUntilMs === null) continue;
    out.push({
      id,
      fingerprint: asString(entry?.fingerprint) ?? id,
      name: asString(entry?.name) ?? "",
      deniedUntilMs,
      strikes: asNullableNumber(entry?.strikes) ?? 1,
    });
  }
  return out;
}

const hexOf = (value: string): string => value.replace(/\s+/g, "").toLowerCase();

/** Whether two computers are the same one: by full fingerprint when both carry it, else by the short id. */
export function sameDeniedComputer(
  a: { readonly id: string; readonly fingerprint: string },
  b: { readonly id: string; readonly fingerprint: string },
): boolean {
  const [fa, fb] = [hexOf(a.fingerprint), hexOf(b.fingerprint)];
  return fa.length === 40 && fb.length === 40 ? fa === fb : hexOf(a.id) === hexOf(b.id);
}

/** Ends a denial. The host takes the short id or the full fingerprint; the fingerprint names one computer only. */
export async function clearDeniedJoin(
  config: FleetHostHttpConfig,
  denied: { readonly id: string; readonly fingerprint: string },
  fetchImpl: FetchLike,
): Promise<boolean> {
  const id = hexOf(denied.fingerprint).length === 40 ? denied.fingerprint : denied.id;
  const rec = asRecord(await call(config, "/api/account/denied/clear", fetchImpl, { id }));
  return rec?.cleared === true;
}

/**
 * Starts the browser confirmation of a fleet reset. It names no local callback, and an answer that offers a direct
 * provider page or another intent is refused: an ordinary sign-in must never stand in for the confirmation page.
 */
export async function startFleetResetLogin(
  config: FleetHostHttpConfig,
  provider: CloudAuthProvider,
  loginUrl: string | undefined,
  fetchImpl: FetchLike,
): Promise<CloudLoginStartPayload> {
  const raw = await call(config, "/api/account/login", fetchImpl, {
    provider,
    intent: FLEET_RESET_INTENT,
    ...(loginUrl ? { loginUrl } : {}),
  });
  const login = parseLoginStart(raw, provider);
  const intent = asString(asRecord(raw)?.intent);
  if (login.directOAuthUrl || (intent !== null && intent !== FLEET_RESET_INTENT)) {
    throw new AccountHttpError("This host cannot reset the fleet.", 501, "fleet_reset_unsupported");
  }
  return login;
}

/** One request waits up to 100 s for the browser confirmation, then answers 428; the caller sends the same one again. */
export async function postFleetReset(
  config: FleetHostHttpConfig,
  input: FleetResetInput,
  fetchImpl: FetchLike,
  signal: AbortSignal,
): Promise<CloudAccountStatusPayload> {
  const raw = await call(
    config,
    "/api/account/fleet/reset",
    fetchImpl,
    { ...input, confirmPhrase: FLEET_RESET_CONFIRM_PHRASE },
    signal,
  );
  const parsed = parseCloudAccountStatus(raw);
  if (!parsed) throw new Error("malformed fleet reset response");
  return parsed;
}

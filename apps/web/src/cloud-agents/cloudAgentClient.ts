// The web's one way to send cloud_agent (crates/goat2-contracts/src/cloud_agent.rs). A read may be asked again at any time. The
// host runs a start or a control once per request key. A start keeps its key on this device until its outcome is known
// (cloudStartKeys.ts), and a message keeps its key after a lost answer. Every other step (sleep, wake, stop, a new limit) ends in
// the same place when it runs twice, so each press has its own key: a person can always stop a session that costs money.
import type { CloudAgentControl, CloudAgentPreflightRequest, CloudAgentProviderOverview, CloudAgentRepoPreflight, CloudAgentRequest, CloudAgentResult, CloudAgentSessionState, CloudAgentSpawnRequest, CommandError, MachineRef } from "@goat2/contracts-rs";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { newId } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { forgetStart, needsStartAnother, openStarts, rememberStart, requestPrint } from "./cloudStartKeys.ts";
import { webT } from "../i18n/index.ts";
import { keepCloudTimeline } from "./cloudTimelines.ts";

export type CloudClient = Pick<HostClient, "command">;

export interface CloudFailure {
  readonly ok: false;
  readonly reason: string;
  readonly message: string;
  /** refused: nothing happened. lost: no usable answer, and the same request asks again. unknown: the host cannot say either. */
  readonly outcome: "refused" | "lost" | "unknown";
  /** The provider's host looked at the request and turned it down. A refusal on the way there says nothing about an earlier try. */
  readonly judged: boolean;
}
export type CloudAnswer<T> = { readonly ok: true; readonly value: T } | CloudFailure;

/** The host works on a request for 20 seconds. Another machine adds the way there and back. */
const ANSWER_MS = 45_000;

const REFUSALS: ReadonlySet<string> = new Set(["invalid_request", "unauthenticated", "permission_denied", "not_found", "failed_precondition", "resource_exhausted"]);
/** "unavailable" also covers a connection that broke on the way, so only these reasons say that nothing was done. */
const NEVER_RAN: ReadonlySet<string> = new Set(["not_connected", "not_available", "remote_outdated"]);
const nothingHappened = (error: CommandError): boolean => REFUSALS.has(error.code) || NEVER_RAN.has(error.reason);

export function cloudFailure(error: CommandError | undefined): CloudFailure {
  const reason = error?.reason ?? error?.code ?? "internal";
  return {
    ok: false,
    reason,
    message: error ? localizeHostError(error.message) : webT("appError.hostDidNotAnswer"),
    judged: error !== undefined && (error.code === "failed_precondition" || error.code === "not_found" || error.reason === "rate_limited") && !NEVER_RAN.has(error.reason),
    outcome: error?.reason === "unknown_outcome" ? "unknown" : error && nothingHappened(error) ? "refused" : "lost",
  };
}

async function send(client: CloudClient, request: CloudAgentRequest, machine: MachineRef | null, key: string = newId()): Promise<CloudAnswer<CloudAgentResult>> {
  const body = { type: "cloud_agent" as const, request, ...(machine ? { machine } : {}) };
  const readOnly = request.kind !== "spawn" && request.kind !== "control";
  const result = await client.command(body, key, { timeoutMs: ANSWER_MS, readOnly });
  const value = result.value?.cloudAgent;
  return result.ok && value ? { ok: true, value } : cloudFailure(result.error);
}

async function expect<K extends CloudAgentResult["kind"]>(
  client: CloudClient, request: CloudAgentRequest, machine: MachineRef | null, kind: K, key?: string,
): Promise<CloudAnswer<Extract<CloudAgentResult, { kind: K }>>> {
  const answer = await send(client, request, machine, key);
  if (!answer.ok) return answer;
  const value = answer.value;
  return value.kind === kind ? { ok: true, value: value as Extract<CloudAgentResult, { kind: K }> } : cloudFailure(undefined);
}

/** The session of an answer. Its conversation goes to where the open session reads it. */
function sessionOf(client: CloudClient, machine: MachineRef | null, answer: CloudAnswer<Extract<CloudAgentResult, { kind: "session" }>>): CloudAnswer<CloudAgentSessionState> {
  if (!answer.ok) return answer;
  const { session, timeline } = answer.value;
  keepCloudTimeline(client, machine, session.id, timeline);
  return { ok: true, value: session };
}

export async function readCloudOverview(client: CloudClient, machine: MachineRef | null): Promise<CloudAnswer<ReadonlyArray<CloudAgentProviderOverview>>> {
  const answer = await expect(client, { kind: "overview" }, machine, "overview");
  return answer.ok ? { ok: true, value: answer.value.providers } : answer;
}

export async function checkCloudRepos(client: CloudClient, input: CloudAgentPreflightRequest, machine: MachineRef | null): Promise<CloudAnswer<CloudAgentRepoPreflight>> {
  const answer = await expect(client, { kind: "preflight", input }, machine, "preflight");
  return answer.ok ? { ok: true, value: answer.value.preflight } : answer;
}

/** The window came back, maybe from the provider's page: refusals known so far may no longer hold. */
export function forgetCloudRefusals(client: CloudClient, input: Pick<CloudAgentPreflightRequest, "providerId" | "providerInstanceId">, machine: MachineRef | null) {
  return expect(client, { kind: "invalidatePreflight", reason: "window_focused", ...input }, machine, "preflightInvalidated");
}

export async function listCloudSessions(client: CloudClient, machine: MachineRef | null, limit = 50): Promise<CloudAnswer<ReadonlyArray<CloudAgentSessionState>>> {
  const answer = await expect(client, { kind: "sessions", limit }, machine, "sessions");
  return answer.ok ? { ok: true, value: answer.value.sessions } : answer;
}

/** refresh asks the provider. The host never wakes a machine for a read, and callers ask only about a session that works. */
export async function readCloudSession(client: CloudClient, id: string, machine: MachineRef | null, refresh: boolean): Promise<CloudAnswer<CloudAgentSessionState>> {
  const answer = await expect(client, { kind: "session", id, ...(refresh ? { refresh } : {}) }, machine, "session");
  return sessionOf(client, machine, answer);
}

const startPrint = (input: CloudAgentSpawnRequest, machine: MachineRef | null) => requestPrint([machine?.nodeId ?? null, input]);

/** An earlier start may still be running, so a person has to say that this one is meant as another. */
export const isAnotherStart = (input: CloudAgentSpawnRequest, machine: MachineRef | null): boolean => needsStartAnother(startPrint(input, machine));

export async function startCloudSession(client: CloudClient, input: CloudAgentSpawnRequest, machine: MachineRef | null): Promise<CloudAnswer<CloudAgentSessionState>> {
  const print = startPrint(input, machine);
  const open = openStarts().find((start) => start.print === print);
  const start = { key: open?.key ?? newId(), print, said: "lost" as const, at: open?.at ?? Date.now() };
  rememberStart(start);
  const answer = await expect(client, { kind: "spawn", input }, machine, "session", start.key);
  // An earlier try with this key may have started. That this one was refused on its way does not change that.
  if (answer.ok || (answer.outcome === "refused" && (!open || answer.judged))) forgetStart(start.key);
  else if (answer.outcome === "unknown") rememberStart({ ...start, said: "unknown" });
  return sessionOf(client, machine, answer);
}

/** Keys of messages whose answer was lost, by window connection and exact message. */
const lostMessages = new WeakMap<object, Map<string, string>>();

export async function controlCloudSession(client: CloudClient, id: string, control: CloudAgentControl, machine: MachineRef | null): Promise<CloudAnswer<CloudAgentSessionState>> {
  const kept = lostMessages.get(client) ?? new Map<string, string>();
  lostMessages.set(client, kept);
  const print = requestPrint([machine?.nodeId ?? null, id, control]);
  const earlier = kept.get(print);
  const key = earlier ?? newId();
  const answer = await expect(client, { kind: "control", id, control }, machine, "session", key);
  // Once the host says it does not know, the key tells nothing more. The screen warns before the message goes out again.
  const open = !answer.ok && (answer.outcome === "lost" || (answer.outcome === "refused" && earlier !== undefined && !answer.judged));
  if (control.kind === "send" && open) kept.set(print, key);
  else kept.delete(print);
  return sessionOf(client, machine, answer);
}

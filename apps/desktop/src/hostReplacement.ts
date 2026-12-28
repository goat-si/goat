// Ending a goat2-host this app is attached to: only one proven started by this app install (hostOwnership.ts) is ever
// asked to stop. Used by "Restart host" and by a full desktop update (hostSupervisor.ts). No Electron imports.
import { processAlive, readHostRecord } from "./hostAttach.ts";
import { readStopping, stopForReplacement, stopNow } from "./hostLifecycleClient.ts";
import { processIdentity, proveReplaceable, type ProvenHostRecord } from "./hostOwnership.ts";
import { endRecordedEngineGroups, killGroup, sleep } from "./hostProcessGroup.ts";
import { canReplaceHost, hostReleaseChannel } from "./hostReleaseOrder.ts";
import type { HostRecord } from "./hostAttach.ts";
import type { HostStopResult, HostSupervisorOptions, ReplaceOutcome } from "./hostSupervisorContract.ts";

export type AttachedStop =
  /** The host accepted: it is ending itself and its engines. */
  | { readonly kind: "stopping"; readonly record: ProvenHostRecord }
  | { readonly kind: "busy"; readonly record: ProvenHostRecord; readonly busyThreads: number }
  /** foreign: a host this app may never stop (a service, another install) or never replaces (a newer one). transient: a later look may still prove it. */
  | { readonly kind: "refused"; readonly reason: string; readonly foreign: boolean; readonly transient: boolean };

export interface AttachedStopRequest {
  readonly dataDir: string;
  readonly ownerId: string;
  /** The host this app is attached to now; the proof counts only for that process. */
  readonly attachedPid: () => number | null;
  readonly stillWanted?: () => boolean;
  /** The version the stop-if-idle fence checks, or null when that host must not be replaced. */
  readonly replacementFor: (running: string) => string | null;
  /** The person agreed to stop running work. Without it the host itself decides idle. */
  readonly force: boolean;
  readonly unattended?: boolean;
}

/** The version to name when "target" replaces "running": forward on one channel, any switch across channels. */
export function updateReplacement(running: string, target: string): string | null {
  const channel = hostReleaseChannel(running);
  if (channel === null || channel !== hostReleaseChannel(target)) return running;
  return canReplaceHost(running, target) ? target : null;
}

/** A stop whose reply was lost may still have landed: the host then says it is stopping, or is gone. */
async function stopLanded(record: HostRecord): Promise<boolean> {
  for (let look = 0; look < 10; look += 1) {
    if (!processAlive(record.pid)) return true;
    const stopping = await readStopping(record);
    if (stopping !== null) return stopping;
    await sleep(200);
  }
  return false;
}

/** Sends the stop: force ends running work, otherwise the host itself decides idle under its admission fence. */
export async function sendStop(record: HostRecord, replacement: string, force: boolean, unattended = false): Promise<HostStopResult> {
  const { status, busy } = force ? { status: await stopNow(record, unattended), busy: 0 } : await stopForReplacement(record, replacement);
  if (status === 200 || (status === 0 && (await stopLanded(record)))) return { kind: "stopped" };
  if (status === 409 && busy > 0) return { kind: "busy", busyThreads: busy };
  return { kind: "refused", reason: status === 409 ? unattended ? "the host installs an update of its own, or is detached or already stopping." : "the host refused: it is detached or already stopping." : "the host did not accept the stop." };
}

export async function requestAttachedStop(request: AttachedStopRequest): Promise<AttachedStop> {
  const refused = (reason: string, foreign = false, transient = false): AttachedStop => ({ kind: "refused", reason, foreign, transient });
  const { dataDir, ownerId, force } = request;
  const proof = await proveReplaceable({ dataDir, ownerId });
  const attached = request.attachedPid();
  if (attached === null || (proof.kind !== "refused" && proof.record.pid !== attached)) return refused("the host changed meanwhile.");
  if (proof.kind === "refused") return refused(proof.reason, proof.transient !== true, proof.transient === true);
  const { record } = proof;
  const replacement = request.replacementFor(record.version);
  if (replacement === null) return refused("the bundled host is older, on a different release channel, or has no comparable version.", true);
  if (proof.kind === "busy" && !force) return proof;
  // A queued restart that was cancelled while this attempt ran sends nothing.
  if (request.stillWanted?.() === false) return refused("cancelled.");
  if (force) {
    // The explicit stop is accepted in every state, so a host whose owner changed since the proof must be caught here.
    const now = readHostRecord(dataDir);
    if (now === null || now.instance !== record.instance || now.owner !== record.owner) return refused("the host changed meanwhile.");
  }
  const sent = await sendStop(record, replacement, force, request.unattended);
  if (sent.kind === "stopped") return { kind: "stopping", record };
  return sent.kind === "busy" ? { ...sent, record } : refused(sent.kind === "refused" ? sent.reason : "the host did not accept the stop.");
}

/** "Restart host" (HostSupervisor.replaceAttached): ends the attached host for the version this app ships. */
export async function replaceAttachedHost(request: Omit<AttachedStopRequest, "replacementFor"> & {
  readonly options: HostSupervisorOptions;
  /** Called as soon as the host accepted, before anything else can react to it going away. */
  readonly accepted: () => void;
}): Promise<ReplaceOutcome> {
  const { options, force, accepted } = request;
  const bundled = options.expectedVersion;
  const stop = await requestAttachedStop({ ...request, replacementFor: (running) => (bundled && canReplaceHost(running, bundled) ? bundled : null) });
  if (stop.kind === "busy") return stop;
  if (stop.kind === "refused") return { kind: "refused", reason: stop.reason, ...(stop.transient ? { transient: true } : {}) };
  const { record } = stop;
  accepted();
  options.log?.(`replacing attached host pid=${record.pid} version=${record.version}: proven started by this app and ${force ? "stopped on request" : "idle"}`);
  await waitForAttachedEnd(record, options);
  return { kind: "replaced", previousPid: record.pid };
}

/** Waits for a host that accepted a stop. The host stops its engines (own groups) itself. Only if its leader is still
 * running, with the identity host.json recorded (never a reused pid), is its group signalled. */
export async function waitForAttachedEnd(
  record: ProvenHostRecord,
  options: Pick<HostSupervisorOptions, "dataDir" | "stopGraceMs" | "killWaitMs" | "killGroup" | "log">,
): Promise<void> {
  const grace = options.stopGraceMs ?? 5_000;
  const deadline = Date.now() + grace + 5_000;
  while (processAlive(record.pid) && Date.now() < deadline) await sleep(100);
  if (!processAlive(record.pid) || (await processIdentity(record.pid)) !== record.identity) return;
  const empty = await (options.killGroup ?? killGroup)(record.pgid, grace, options.killWaitMs);
  if (!empty) options.log?.(`replaced host group ${record.pgid} still has processes after SIGKILL`);
  // Its shutdown was cut short: the engines it recorded run in their own groups.
  await endRecordedEngineGroups(options.dataDir, record.pid, record.instance, (line) => options.log?.(line));
}

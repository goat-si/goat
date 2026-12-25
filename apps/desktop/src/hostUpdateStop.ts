// The host's part of a full desktop update (HostSupervisor.stopForUpdate): the app is about to quit into the new version,
// so its host stops now, whether this app started it or is only attached to it. Loaded only then. No Electron imports.
import { healthOf, readHostRecord } from "./hostAttach.ts";
import { sleep } from "./hostProcessGroup.ts";
import { requestAttachedStop, sendStop, updateReplacement, waitForAttachedEnd } from "./hostReplacement.ts";
import type { HostStopResult, HostSupervisorOptions } from "./hostSupervisorContract.ts";

export interface UpdateStopRequest {
  readonly options: HostSupervisorOptions;
  readonly ownerId: string;
  /** Release tag of the version the app updates to. */
  readonly target: string;
  readonly force: boolean;
  /** Nobody watches: the host refuses a forced stop while it installs something. */
  readonly unattended: boolean;
  readonly attachedPid: () => number | null;
  /** A lookup for a running host is under way: not attached now does not mean that none runs. */
  readonly looking: () => boolean;
  /** The ready host this app started, or null. */
  readonly owned: { readonly pid: number; readonly token: string | null } | null;
  readonly stillOurs: () => boolean;
  readonly attachedWork: () => Promise<{ readonly busyThreads: number } | null>;
  /** The host accepted the stop; called before anything else can react to it going away. */
  readonly accepted: (attached: boolean) => void;
}

export async function stopHostForUpdate(request: UpdateStopRequest): Promise<HostStopResult> {
  const { options: { dataDir }, owned, target, force, unattended, stillOurs } = request;
  for (let look = 0; look < 100 && request.looking(); look += 1) await sleep(100);
  if (request.looking()) return { kind: "refused", reason: "the host changed meanwhile." };
  if (request.attachedPid() !== null) return stopAttached(request);
  if (owned === null || dataDir === undefined) return { kind: "none" };
  const result = await stopOwned({ dataDir, ...owned, target, force, unattended, stillOurs });
  if (result.kind === "stopped") request.accepted(false);
  return result;
}

async function stopAttached(request: UpdateStopRequest): Promise<HostStopResult> {
  const { options, ownerId, target, force, unattended, attachedPid, attachedWork } = request;
  const stopRequest = {
    dataDir: options.dataDir ?? "", ownerId, force, unattended, attachedPid,
    replacementFor: (running: string) => updateReplacement(running, target),
  };
  let stop = await requestAttachedStop(stopRequest);
  for (let look = 0; look < 3 && stop.kind === "refused" && stop.transient; look += 1) {
    await sleep(500);
    stop = await requestAttachedStop(stopRequest);
  }
  if (stop.kind === "busy") return { kind: "busy", busyThreads: stop.busyThreads };
  if (stop.kind === "refused") {
    options.log?.(`the attached host was not stopped for the update: ${stop.reason}`);
    if (!stop.foreign) return { kind: "refused", reason: stop.reason };
    // Not this app's to stop, or newer than the update. Idle, it does not hold the app's update back; on Windows the update helper ends the
    // host of this install folder itself, so a person who agreed to stop the work gets the full update there too.
    const work = await attachedWork();
    if (work?.busyThreads === 0 || (force && process.platform === "win32")) return { kind: "none" };
    return force || work === null ? { kind: "refused", reason: stop.reason } : { kind: "busy", busyThreads: work.busyThreads };
  }
  request.accepted(true);
  options.log?.(`stopping attached host pid=${stop.record.pid} version=${stop.record.version} for the update to ${target}`);
  await waitForAttachedEnd(stop.record, options);
  return { kind: "stopped" };
}

/** The stop of the ready host this app spawned, right before an update quits the app. Idle: the host closes run
 * admission while it tests idle, so a run starting after a UI count cannot be lost. */
async function stopOwned(owned: {
  readonly dataDir: string;
  readonly pid: number;
  readonly token: string | null;
  readonly target: string;
  readonly force: boolean;
  readonly unattended: boolean;
  readonly stillOurs: () => boolean;
}): Promise<HostStopResult> {
  const refused = (reason: string): HostStopResult => ({ kind: "refused", reason });
  const record = readHostRecord(owned.dataDir);
  // The explicit stop is accepted in every state: a host that was detached meanwhile is caught by its owner here.
  if (!record || record.owner !== "app" || record.pid !== owned.pid || !record.token || record.token !== owned.token) return refused("the host changed meanwhile.");
  // Same-channel updates prove forward order; cross-channel and preview switches already passed DesktopUpdates'
  // transition checks and only stop this app's own child process.
  const replacement = updateReplacement(record.version, owned.target);
  if (replacement === null) return refused("the bundled host is older, on a different release channel, or has no comparable version.");
  if (!owned.force) {
    let health = await healthOf(record);
    for (let look = 0; look < 3 && health === null; look += 1) health = await healthOf(record);
    if (health?.version !== record.version) return refused("the server on its port does not report the start its records name.");
  }
  if (!owned.stillOurs()) return refused("the host changed meanwhile.");
  return sendStop(record, replacement, owned.force, owned.unattended);
}

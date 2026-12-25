// Which artifacts are saved for offline reading, for whom, and when a copy stops being true (docs/design/artifacts-p2-p4.md
// section 4.1). Only an artifact that lives elsewhere is saved: on another machine, or on any machine for the hosted web.
// A copy belongs to the signed-in account. A temporary web session saves nothing, and signing out deletes everything.
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { getHostedAuthSnapshot, subscribeHostedAuth } from "../../hosted/hostedAuth.ts";
import { getHostedWorkspaceSnapshot } from "../../hosted/hostedRuntime.ts";
import { isHostedWeb } from "../../hosted/hostedHttp.ts";
import { getArtifact, readArtifactText, type ArtifactRef } from "../api.ts";
import { utf8, type OfflineEntry } from "./offlinePlan.ts";
import { dropCopy, listCopies, markChecked, OFFLINE_DATABASE, putCopy, takeCopy } from "./offlineStore.ts";

/** Copies asked about at a time after a feed starts. */
const CHECK_PAGE = 25;
/** Copies of this window's own app, which has no hosted account. */
const DEVICE_OWNER = "device";

export interface SavedCopy {
  readonly entry: OfflineEntry;
  readonly text: string;
}

/** Whose copies this window may read and write now; null for a temporary session and while signed out. */
export function copyOwner(): string | null {
  if (!isHostedWeb()) return DEVICE_OWNER;
  const { status, session } = getHostedAuthSnapshot();
  return status === "authenticated" && session && session.mode !== "temporary_web_session" ? "account:" + session.account.accountId : null;
}

/** When this window's person signed in: before it loaded, or when their account last appeared here. */
let signedInAt = performance.timeOrigin;
let signedIn = copyOwner() !== null;
subscribeHostedAuth(() => {
  const now = copyOwner() !== null;
  if (now && !signedIn) signedInAt = Math.max(Date.now(), signedOutAt() + 1);
  signedIn = now;
});

/** When any window of this browser last signed out (hosted/hostedAuth.ts). */
function signedOutAt(): number {
  if (!isHostedWeb()) return 0;
  try { return Number(localStorage.getItem(OFFLINE_DATABASE) ?? 0); } catch { return Infinity; }
}

/** The machine an artifact lives on, when that is not this device. */
export function copyNode(machine: MachineRef | null): { readonly nodeId: string; readonly name: string } | null {
  if (machine) return { nodeId: machine.nodeId, name: machine.name || machine.nodeId };
  if (!isHostedWeb()) return null;
  const nodeId = getHostedAuthSnapshot().activeNodeId;
  if (!nodeId) return null;
  return { nodeId, name: getHostedWorkspaceSnapshot().hosts.find((host) => host.nodeId === nodeId)?.name ?? nodeId };
}

function copyKey(owner: string, nodeId: string, artifactId: string): string {
  return [owner, nodeId, artifactId].join("\u0000");
}

async function sha256(bytes: Uint8Array<ArrayBuffer>): Promise<string | null> {
  if (typeof crypto === "undefined" || !crypto.subtle) return null;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** Saves the artifact's latest version unless that version is saved already. Reads its text once. */
export async function keepCopy(client: HostClient, ref: ArtifactRef, record: ArtifactRecord): Promise<boolean> {
  const owner = copyOwner();
  const node = copyNode(ref.machine);
  if (!owner || !node) return false;
  // The account that asked is the only one this write is for, however long the read takes.
  // Asked again at the write: a sign-out since, here or in another window, leaves nothing behind.
  const since = signedInAt;
  const allowed = () => signedOutAt() < since && copyOwner() === owner;
  if (!allowed()) return false;
  const key = copyKey(owner, node.nodeId, ref.artifactId);
  const now = Date.now();
  const held = (await listCopies(now)).find((entry) => entry.key === key);
  followCopies(client);
  if (held?.version === record.latestVersion) { await markChecked(key, now, true); return true; }
  const answer = await readArtifactText(client, ref, record.latestVersion);
  if (!answer.ok || !allowed()) return false;
  const { artifact, version, text } = answer.value;
  const bytes = utf8(text);
  if (version.version !== artifact.latestVersion || (await sha256(bytes)) !== version.contentSha256) return false;
  const saved = await putCopy({
    key, owner, nodeId: node.nodeId, machineName: node.name, artifactId: ref.artifactId, version: version.version,
    contentSha256: version.contentSha256, title: artifact.title, kind: artifact.kind, savedAtMs: Date.now(),
  }, bytes, Date.now(), allowed);
  if (!saved) return false;
  followCopies(client);
  // A delete or a newer version that came while the text was on its way had no copy to drop yet.
  await checkCopy(client, ref.machine, node.nodeId, { key, owner, artifactId: ref.artifactId, version: version.version });
  return true;
}

/** The saved copy of an artifact, checked against its hash; a damaged one is dropped. */
export async function savedCopy(machine: MachineRef | null, artifactId: string): Promise<SavedCopy | null> {
  const owner = copyOwner();
  const node = copyNode(machine);
  return owner && node ? readCopy(copyKey(owner, node.nodeId, artifactId)) : null;
}

export async function readCopy(key: string): Promise<SavedCopy | null> {
  const owner = copyOwner();
  const taken = await takeCopy(key, Date.now());
  if (!taken || !owner || taken.entry.owner !== owner) return null;
  if ((await sha256(taken.text)) !== taken.entry.contentSha256) { await dropCopy(key); return null; }
  return { entry: taken.entry, text: new TextDecoder().decode(taken.text) };
}

/** This account's copies, last used first. */
export async function savedCopies(): Promise<readonly OfflineEntry[]> {
  const owner = copyOwner();
  return owner ? (await listCopies(Date.now())).filter((entry) => entry.owner === owner) : [];
}

export async function forgetCopy(machine: MachineRef | null, artifactId: string): Promise<void> {
  const owner = copyOwner();
  const node = copyNode(machine);
  if (owner && node) await dropCopy(copyKey(owner, node.nodeId, artifactId));
}

const followed = new WeakMap<HostClient, Map<string, () => void>>();

/** The machines this window reaches through `client` that have saved copies: null is the connected one. */
async function machinesWithCopies(): Promise<ReadonlyMap<string, MachineRef | null>> {
  const connected = copyNode(null)?.nodeId;
  const machines = new Map<string, MachineRef | null>();
  for (const entry of await savedCopies()) machines.set(entry.nodeId, entry.nodeId === connected ? null : { nodeId: entry.nodeId, name: entry.machineName });
  return machines;
}

/**
 * Follows every machine with saved copies, whether or not a view shows its artifacts: a deleted artifact's copy goes, and
 * so does one whose artifact has a newer version. Each time a feed starts, all copies of that machine are asked about,
 * because changes while there was no feed went unheard.
 */
export function followCopies(client: HostClient): void {
  const known = followed.get(client) ?? new Map<string, () => void>();
  followed.set(client, known);
  void machinesWithCopies().then((machines) => {
    for (const [nodeId, machine] of machines) {
      // A machine this window connected to and one it reaches through another are different feeds.
      const key = [copyOwner() ?? "", nodeId, machine ? "remote" : "connected"].join("\u0000");
      if (known.has(key)) continue;
      known.set(key, () => undefined);
      known.set(key, client.watchArtifactUpdates(machine, (event) => {
        const owner = copyOwner();
        // The connected machine changed under this watch (a host switch): its events are another machine's.
        if (!owner || copyNode(machine)?.nodeId !== nodeId) return;
        if (event === "started") void checkCopies(client, machine, nodeId);
        else void dropCopy(copyKey(owner, nodeId, event.artifact.artifactId), event.deleted ? undefined : event.artifact.latestVersion);
      }));
    }
  });
}

const checking = new Map<string, symbol>();

/** Asks a machine about one copy: drops it when it is gone or older. Answers whether the machine answered. */
async function checkCopy(client: HostClient, machine: MachineRef | null, nodeId: string, entry: Pick<OfflineEntry, "key" | "owner" | "artifactId" | "version">): Promise<boolean> {
  const answer = await getArtifact(client, { artifactId: entry.artifactId, machine });
  if (copyOwner() !== entry.owner || copyNode(machine)?.nodeId !== nodeId) return false;
  if (answer.ok) {
    if (answer.value.artifact.latestVersion > entry.version) await dropCopy(entry.key, answer.value.artifact.latestVersion);
    else await markChecked(entry.key, Date.now());
    return true;
  }
  if (answer.reason !== "not_found" && answer.reason !== "artifact_not_found") return false;
  await dropCopy(entry.key);
  return true;
}

/** Asks a machine about all its copies, the ones checked longest ago first, and drops what is gone or older. */
export async function checkCopies(client: HostClient, machine: MachineRef | null, nodeId: string): Promise<void> {
  const run = Symbol(nodeId);
  checking.set(nodeId, run);
  const mine = (await savedCopies()).filter((entry) => entry.nodeId === nodeId).sort((a, b) => a.checkedAtMs - b.checkedAtMs || (a.key < b.key ? -1 : 1));
  for (let from = 0; from < mine.length; from += CHECK_PAGE) {
    const reached = await Promise.all(mine.slice(from, from + CHECK_PAGE).map((entry) => checkCopy(client, machine, nodeId, entry)));
    // A machine that stopped answering is asked again when its feed starts anew.
    if (reached.includes(false) || checking.get(nodeId) !== run) return;
  }
}

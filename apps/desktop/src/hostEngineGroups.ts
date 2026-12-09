// The engine process groups an ended host left behind (split out of ./hostProcessGroup.ts). Only an ended host's
// cleanup reaches this, so the supervisor loads it with import() and it stays out of the desktop boot chunk
// (bootBundle.test.ts budget). No Electron imports.
import { readFileSync } from "node:fs";
import { hostRecordPath, parseHostRecord } from "./hostAttach.ts";
import { processIdentity } from "./hostOwnership.ts";
import { groupAlive, signalGroup } from "./hostProcessGroup.ts";

/** How endRecordedEngineGroups reaches processes; tests pass fakes. */
export interface EngineGroupOps {
  readonly platform: NodeJS.Platform;
  readonly alive: (pgid: number) => boolean;
  readonly identity: (pid: number) => Promise<string | null>;
  readonly kill: (pgid: number) => void;
}

const platformEngineOps = (): EngineGroupOps => ({
  platform: process.platform,
  alive: (pgid) => groupAlive(pgid),
  identity: processIdentity,
  kill: (pgid) => signalGroup(pgid, "SIGKILL"),
});

/**
 * SIGKILLs the engine process groups an ended host recorded in <dataDir>/host.json (engineGroups,
 * crates/goat2-host-service host_process.rs GroupRecord). Engines (codex and the like) run in their own
 * groups, so the host-group signal never reaches them: the host ends them itself in its shutdown and
 * then removes host.json. A host.json still naming this host means its shutdown was cut short (the
 * app's grace ran out, or it crashed), and those engines would run on until the next host start
 * (server.rs kill_leftovers). Only a record of this very server start (its pid and the instance it
 * published, so a later host that got the same pid is never taken for it), and only a group whose
 * leader still has the recorded identity (start time + executable, as kill_leftovers), so a reused
 * group id is never signalled. POSIX only. The identity probes run at once under one deadline that
 * never waits for a probe to exit; each group is signalled right after its own probe matched (a result
 * kept while slower probes run could outlive its group), and nothing after the deadline. Resolves with
 * the groups signalled.
 */
export async function endRecordedEngineGroups(
  dataDir: string | undefined,
  hostPid: number,
  hostInstance: string | undefined,
  log: (line: string) => void,
  ops: EngineGroupOps = platformEngineOps(),
  deadlineMs = 3_000,
): Promise<number[]> {
  if (dataDir === undefined || ops.platform === "win32" || hostInstance === undefined || hostInstance === "") return [];
  let raw: unknown;
  let text: string;
  try {
    text = readFileSync(hostRecordPath(dataDir), "utf8");
    raw = JSON.parse(text);
  } catch {
    return [];
  }
  const record = parseHostRecord(text);
  if (record === null || record.pid !== hostPid || record.instance !== hostInstance) return [];
  const groups = (raw as { engineGroups?: unknown }).engineGroups;
  if (!Array.isArray(groups)) return [];
  const candidates: Array<{ pgid: number; identity: string }> = [];
  for (const group of groups as Array<{ pgid?: unknown; identity?: unknown }>) {
    const { pgid, identity } = group ?? {};
    if (typeof pgid !== "number" || !Number.isSafeInteger(pgid) || pgid <= 1 || pgid === hostPid || pgid === process.pid) continue;
    if (typeof identity !== "string" || identity === "" || !ops.alive(pgid)) continue;
    candidates.push({ pgid, identity });
  }
  if (candidates.length === 0) return [];
  const ended: number[] = [];
  let expired = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<"late">((resolveLate) => {
    timer = setTimeout(() => resolveLate("late"), deadlineMs);
  });
  const probe = async (group: { pgid: number; identity: string }): Promise<void> => {
    const now = await ops.identity(group.pgid).catch(() => null);
    if (expired || now !== group.identity) return;
    ops.kill(group.pgid);
    ended.push(group.pgid);
  };
  const outcome = await Promise.race([Promise.all(candidates.map(probe)).then(() => "done" as const), deadline]);
  clearTimeout(timer);
  if (outcome === "late") {
    expired = true;
    log(`some engine groups of host pid ${hostPid} not checked within ${deadlineMs} ms; left to the next host start`);
  }
  if (ended.length > 0) log(`ended engine groups ${ended.join(", ")} that host pid ${hostPid} left behind`);
  return [...ended];
}

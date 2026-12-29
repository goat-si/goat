import { readFileSync } from "node:fs";
import { hostRecordPath, parseHostRecord } from "./hostAttach.ts";
import { processIdentity } from "./hostOwnership.ts";
import { groupAlive, signalGroup } from "./hostProcessGroup.ts";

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

// Engines have separate process groups and survive an interrupted host shutdown.
// Check the host instance and each leader's start time and executable to avoid reused IDs.
// Signal each match immediately since waiting for other probes could invalidate it.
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

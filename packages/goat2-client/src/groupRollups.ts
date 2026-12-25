// Exact thread counts per group, as the host reports them beside its cards (zero_idle_bootstrap/1).
import type { GroupReadResult, GroupRollupSummary, HostFrame, MachineRef } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "./wire.ts";

type GroupRollupsFrame = Extract<HostFrame, { type: "group_rollups" }>;

/** One machine's rows. A machine without an entry has not reported yet: its counts are unknown, not zero. */
interface MachineGroupRollups {
  readonly epoch: string;
  readonly rows: ReadonlyMap<string, GroupRollupSummary>;
  readonly totals: GroupRollupsFrame["totals"];
  readonly groupCount: number;
  readonly unreadPending: number;
  readonly omittedCount: number;
  readonly stale: boolean;
}

/** By node id; this host's own rows are under "". */
export type GroupRollups = ReadonlyMap<string, MachineGroupRollups>;

const LOCAL = "";
const NONE: GroupRollups = new Map();

function applyGroupRollupsFrame(machines: GroupRollups, frame: GroupRollupsFrame): GroupRollups {
  const node = frame.nodeId ?? LOCAL;
  const held = machines.get(node);
  // Rows of another epoch are never mixed: a new one always starts with a reset.
  if (!frame.reset && held && held.epoch !== frame.epoch) return machines;
  const rows = new Map(frame.reset ? [] : held?.rows);
  for (const row of frame.rows) {
    if (row.total === 0) rows.delete(row.groupKey);
    else rows.set(row.groupKey, row);
  }
  return new Map(machines).set(node, {
    epoch: frame.epoch,
    rows,
    totals: frame.totals,
    groupCount: frame.groupCount,
    unreadPending: frame.unreadPending ?? 0,
    omittedCount: frame.omittedCount ?? 0,
    stale: frame.stale === true,
  });
}

/**
 * The read of one row the person saw. A refusal means the row is out of date: show the current one and let the person
 * choose again. Never repeat the read with the newer row by yourself, since it can cover news nobody saw.
 */
function markGroupReadCommand(machines: GroupRollups, groupKey: string, untilSeq: number, machine?: MachineRef): CommandBody<"mark_group_read"> | null {
  const held = machines.get(machine?.nodeId ?? LOCAL);
  return held ? { type: "mark_group_read", groupKey, untilSeq, epoch: held.epoch, ...(machine ? { machine } : {}) } : null;
}

export class GroupRollupsFeed {
  private readonly watchers = new Set<(rollups: GroupRollups) => void>();
  private machines: GroupRollups = NONE;
  private readonly command: (body: CommandBody<"mark_group_read">) => Promise<CommandResult>;

  constructor(command: (body: CommandBody<"mark_group_read">) => Promise<CommandResult>) {
    this.command = command;
  }

  watch(cb: (rollups: GroupRollups) => void): () => void {
    this.watchers.add(cb);
    cb(this.machines);
    return () => { this.watchers.delete(cb); };
  }

  /** untilSeq is the latestSeq of the row on screen when the person asked. */
  async markRead(groupKey: string, untilSeq: number, machine?: MachineRef): Promise<GroupReadResult> {
    const body = markGroupReadCommand(this.machines, groupKey, untilSeq, machine);
    if (!body) throw new Error("This machine has not reported its groups yet");
    const answer = await this.command(body);
    const read = answer.value?.groupRead;
    if (!answer.ok || !read) throw new Error(answer.error?.message ?? "The group could not be marked read");
    return read;
  }

  /** Rows arrive on the live cards subscription and with the pages of a group. */
  receive(frame: GroupRollupsFrame): void { this.publish(applyGroupRollupsFrame(this.machines, frame)); }

  /** cards_reset: every machine's rows go, or one machine's. */
  reset(nodeId?: string): void {
    if (nodeId === undefined) this.publish(NONE);
    else if (this.machines.has(nodeId)) {
      const next = new Map(this.machines);
      next.delete(nodeId);
      this.publish(next);
    }
  }

  onOpen(): void {}
  onClosed(): void { this.reset(); }

  private publish(machines: GroupRollups): void {
    if (machines === this.machines) return;
    this.machines = machines;
    for (const cb of [...this.watchers]) cb(machines);
  }
}

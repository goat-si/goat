// Demo routines on several computers (?fake=<scene>&demo=routines and the tests), served as goat2-host does
// (host_status.remoteRoutines): every frame is answered by the computer it names, or by this one without `machine`.
import type { ClientFrame, FleetMachine, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";

type Frame = ClientFrame & { readonly machine?: MachineRef; readonly reqId?: string; readonly scheduledTaskId?: string };
type Task = Record<string, unknown> & { scheduledTaskId: string; title: string; enabled: boolean };

export interface FakeRoutineComputer {
  readonly machine: MachineRef;
  readonly online: boolean;
  readonly tasks: Task[];
  /** It runs a GOAT 2 that serves no routines to other computers. */
  readonly outdated?: boolean;
}

const LAST_RUN = "2026-12-28T07:00:00Z";

export function fakeRoutine(id: string, title: string, prompt: string, more: Record<string, unknown> = {}): Task {
  return {
    routineMode: null, scheduledTaskId: id, title, prompt, enabled: true, projectId: "default", boundThreadId: null, freshSession: false,
    schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] }, notificationPolicy: "all_runs", nextRunAt: "2026-12-29T09:00:00Z",
    lastRunStatus: "succeeded", lastRun: null, recentRuns: [], recentRunsIncomplete: false, lastRunError: null, runCount: 12, lastRunAt: LAST_RUN,
    webhookUrl: null, webhookUrlUnavailableReason: null, webhookSignature: null, webhookSignatureSecretRef: null, createdAt: "2026-12-01T00:00:00Z", ...more,
  };
}

/** This Mac has two routines, Mac Studio four, Mac mini none; lidge is offline and MacBook Air runs an older GOAT 2. */
export function demoRoutineComputers(): FakeRoutineComputer[] {
  const every = (hours: number) => ({ type: "interval", everyMs: hours * 3_600_000 });
  return [
    { machine: { nodeId: "demo-local", name: "MacBook Pro" }, online: true, tasks: [
      fakeRoutine("brief", "Morning brief", "Summarize what changed overnight and what needs me today."),
      fakeRoutine("inbox", "Inbox triage", "Sort new messages and draft replies for the urgent ones.", { schedule: every(2) }),
    ] },
    { machine: { nodeId: "studio-node", name: "Mac Studio" }, online: true, tasks: [
      fakeRoutine("nightly", "Nightly build", "Build the main branch and report any new warnings.", { schedule: { type: "fixed_time", timeOfDay: "02:00" } }),
      fakeRoutine("deps", "Dependency check", "List outdated packages with known security fixes.", { schedule: every(24) }),
      fakeRoutine("ci", "CI failures", "Look at the failed run and name the commit that broke it.", { schedule: { type: "webhook", signature: null }, webhookAuth: "url_token", nextRunAt: null }),
      fakeRoutine("bench", "Weekly benchmark", "Run the benchmark suite and compare with last week.", { enabled: false, schedule: { type: "fixed_time", timeOfDay: "06:00", weekdays: [0] } }),
    ] },
    { machine: { nodeId: "mini-node", name: "Mac mini" }, online: true, tasks: [] },
    { machine: { nodeId: "lidge", name: "lidge" }, online: false, tasks: [] },
    { machine: { nodeId: "air", name: "MacBook Air" }, online: true, tasks: [], outdated: true },
  ];
}

export class FakeRoutines {
  /** Every routine frame in the order it came, so a test can prove which computer was asked. */
  readonly seen: Frame[] = [];
  private made = 0;
  private readonly emit: (frame: HostFrame) => void;
  readonly computers: readonly FakeRoutineComputer[];

  constructor(emit: (frame: HostFrame) => void, computers: readonly FakeRoutineComputer[]) {
    this.emit = emit;
    this.computers = computers;
  }

  fleet(): FleetSnapshot {
    return {
      machines: this.computers.map(({ machine, online }) => ({
        status: { machine, state: online ? "online" : "offline", path: null, directRoute: null, lastSeenAt: online ? null : LAST_RUN }, cached: !online,
      }) as unknown as FleetMachine),
    };
  }

  /** Answers a routine frame; false leaves any other frame to the host. */
  take(frame: ClientFrame): boolean {
    const asked = frame as Frame;
    const local = this.computers[0];
    const computer = asked.machine ? this.computers.find((item) => item.machine.nodeId === asked.machine?.nodeId) : local;
    const answer = (value: Record<string, unknown>) =>
      this.emit({ type: "command_result", reqId: asked.reqId ?? "", ok: true, value } as unknown as HostFrame);
    const refuse = (reason: string, message: string) =>
      this.emit({ type: "command_result", reqId: asked.reqId ?? "", ok: false, error: { code: "failed_precondition", reason, message, retryable: false } } as unknown as HostFrame);
    switch (frame.type) {
      case "list_scheduled_tasks": case "create_scheduled_task": case "update_scheduled_task": case "delete_scheduled_task":
      case "run_scheduled_task": case "list_webhook_deliveries": break;
      default: return false;
    }
    this.seen.push(asked);
    if (!computer) { refuse("machine_not_found", "This computer is not in the fleet."); return true; }
    if (computer.outdated) {
      refuse("remote_outdated", computer.machine.name + " runs an older GOAT 2; update it to manage its routines from this machine");
      return true;
    }
    if (frame.type === "list_scheduled_tasks") { answer({ scheduledTasks: computer.tasks }); return true; }
    if (frame.type === "create_scheduled_task") {
      this.made += 1;
      const task = fakeRoutine("made-" + this.made, frame.title ?? frame.prompt, frame.prompt, {
        schedule: frame.schedule, notificationPolicy: frame.notificationPolicy ?? "all_runs", boundThreadId: frame.boundThreadId ?? null, lastRunStatus: "never", lastRunAt: null, runCount: 0,
      });
      computer.tasks.unshift(task);
      answer({ scheduledTask: task });
      return true;
    }
    if (frame.type === "list_webhook_deliveries") { answer({ webhookDeliveries: [] }); return true; }
    const task = computer.tasks.find((item) => item.scheduledTaskId === asked.scheduledTaskId);
    if (!task) { refuse("scheduled_task_not_found", "This routine is not on " + computer.machine.name + "."); return true; }
    if (frame.type === "delete_scheduled_task") {
      computer.tasks.splice(computer.tasks.indexOf(task), 1);
      answer({ scheduledTaskDeleted: true });
    } else if (frame.type === "run_scheduled_task") {
      Object.assign(task, { lastRunStatus: "running" });
      answer({ scheduledTaskRun: { task, threadId: null } });
    } else {
      for (const key of ["enabled", "title", "prompt", "schedule", "boundThreadId", "notificationPolicy", "gateScript", "gateTimeoutMs"] as const) {
        if (frame[key] !== undefined) Object.assign(task, { [key]: frame[key] });
      }
      answer({ scheduledTask: task });
    }
    return true;
  }
}

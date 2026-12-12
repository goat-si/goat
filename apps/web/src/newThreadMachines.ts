// GOAT 2 seam (lane goat2_ts_composer_machine_picker): the machines the new thread's Run on picker lists. GOAT 1 lists the
// machines a draft can run on in the composer's Run on control (BranchToolbarEnvironmentSelector.tsx:63-76 and ChatView.tsx:
// 1148-1158 @ 916b5ccc1b2): this device first, then the others by name (useLogicalProjectEnvironments.ts:66-69), and a
// machine that is not connected stays listed but disabled with its reason (runOnArrival.ts:68,
// BranchToolbarEnvironmentSelector.tsx:181-198). The owner's 2026-12-05 brief adds a search, each machine's status
// (online/offline, busy, health) and recent picks; those follow the phone's shared Fleet Switcher Sheet
// (apps/mobile/src/features/fleet/fleetModel.ts: search on name and id, Recent capped at 5, a list sorted by reachability).
// Status comes from the host's fleet feed only (FleetMachine: state, the host's work counters, its HostSample).
import type { FleetMachine, FleetSnapshot, MachineRef, Project as WireProject } from "@goat2/contracts-rs";
import { fleetMachineState, type FleetMachineState } from "./fleet/machineState.ts";

/** The phone's Recent cap (fleetModel.ts MAX_RECENT_MACHINES). */
export const MAX_RECENT_NEW_THREAD_MACHINES = 5;
export const RECENT_NEW_THREAD_MACHINES_KEY = "goat2:new-thread-recent-machines:v1";
/** The row key of this machine (the host this window talks to). */
export const THIS_MACHINE_KEY = "this-machine";

export type NewThreadMachineHealth = "ok" | "elevated" | "critical";

export interface NewThreadMachineRow {
  /** THIS_MACHINE_KEY for this machine, else the machine's node id. */
  readonly key: string;
  /** null for this machine (start_thread without a machine). */
  readonly machine: MachineRef | null;
  readonly name: string;
  /** "switched_off" when its connection switch is Off here (#4778): no link, so it cannot take a thread. */
  readonly state: FleetMachineState;
  /** The fleet feed is down: every other machine is last known. */
  readonly reconnecting: boolean;
  /** The host keeps only a last-known record of it (offline/stale, not an online on-demand idle peer). */
  readonly lastKnown: boolean;
  /** Online peer whose on-demand Pen 2 link is currently idle and can be dialed seamlessly (#5517). */
  readonly needsConnect: boolean;
  /** Online peer whose on-demand Pen 2 link is currently dialing (#5517). */
  readonly linkConnecting: boolean;
  /** A new thread can start there now. */
  readonly available: boolean;
  readonly running: number;
  readonly attention: number;
  /** Runs the machine holds back under pressure (HostAdmission.waiting). */
  readonly held: number;
  readonly health: NewThreadMachineHealth;
}

function healthOf(machine: FleetMachine | null): NewThreadMachineHealth {
  const levels = [machine?.sample?.pressure.level, machine?.sample?.disk.level];
  if (levels.includes("critical")) return "critical";
  if (levels.includes("elevated")) return "elevated";
  return "ok";
}

function rowOf(key: string, machine: FleetMachine | null, ref: MachineRef | null, name: string, live: boolean): NewThreadMachineRow {
  const local = ref === null;
  const state: FleetMachineState = machine === null ? "online" : fleetMachineState(machine.status);
  const linkPhase = machine?.status.link?.phase;
  const needsConnect = !local && live && state === "online" && linkPhase === "idle";
  const linkConnecting = !local && live && state === "online" && linkPhase === "connecting";
  // #5517 Bug 3: a newly joined online Pen 2 peer starts with link.phase="idle" and cached=true until
  // open_machine / set_machine_interest dials it. Treat online idle/connecting peers as live-on-demand
  // instead of grayed-out stale "Last known" rows.
  const lastKnown = !local && machine?.cached === true && !needsConnect && !linkConnecting;
  return {
    key,
    machine: ref,
    name,
    state,
    reconnecting: !local && !live,
    lastKnown,
    needsConnect,
    linkConnecting,
    // This machine always takes a new thread (its own host answers); another one while the feed is live and it is online.
    available: local || (live && !lastKnown && state === "online"),
    running: machine?.work?.running ?? machine?.sample?.admission.running ?? 0,
    attention: machine?.work?.attention ?? 0,
    held: machine?.sample?.admission.waiting ?? 0,
    health: healthOf(machine),
  };
}

/** This machine first (v1 sorts the primary environment first), then the reachable machines, then the rest, each by name. */
export function newThreadMachineRows(
  snapshot: FleetSnapshot | null,
  live: boolean,
  localNodeId: string | null,
  thisMachineName: string,
): [NewThreadMachineRow, ...NewThreadMachineRow[]] {
  const machines = snapshot?.machines ?? [];
  const local = localNodeId === null ? null : (machines.find((m) => m.status.machine.nodeId === localNodeId) ?? null);
  const others = machines
    .filter((m) => m.status.machine.nodeId !== localNodeId && !m.status.hidden)
    .map((m) => rowOf(m.status.machine.nodeId, m, m.status.machine, m.status.machine.name.trim() || m.status.machine.nodeId, live));
  others.sort((a, b) => (a.available === b.available ? a.name.localeCompare(b.name) : a.available ? -1 : 1));
  return [rowOf(THIS_MACHINE_KEY, local, null, thisMachineName, live), ...others];
}

/** The phone's search (fleetModel.ts filterAndSortFleetMachines): a case-insensitive match on the name or the node id; also on
 * the machine's project titles, so typing a project finds the machines that have it. */
export function machineMatchesQuery(row: NewThreadMachineRow, query: string, projects: ReadonlyArray<string> = []): boolean {
  const normalized = query.trim().toLowerCase();
  if (normalized.length === 0) return true;
  return (
    row.name.toLowerCase().includes(normalized) ||
    (row.machine?.nodeId.toLowerCase().includes(normalized) ?? false) ||
    projects.some((title) => title.toLowerCase().includes(normalized))
  );
}

// A type (not an interface) so Base UI's grouped items (Group<Item>, an index-signature type) accept it.
export type NewThreadMachineGroup = {
  readonly value: "recent" | "all";
  readonly items: ReadonlyArray<NewThreadMachineItem>;
};
export interface NewThreadMachineItem {
  /** Unique within the list: a machine can show in Recent and in All machines. */
  readonly value: string;
  readonly label: string;
  readonly row: NewThreadMachineRow;
}

/**
 * The picker's list. Searching shows every match in one group. Unsearched, Recent (the last picks still in the fleet,
 * at most 5) sits above All machines once the fleet lists more machines than Recent holds; a shorter list shows each
 * machine once.
 */
export function newThreadMachineGroups(
  rows: ReadonlyArray<NewThreadMachineRow>,
  query: string,
  recentKeys: ReadonlyArray<string>,
  projectsOf: (row: NewThreadMachineRow) => ReadonlyArray<string> = () => [],
): NewThreadMachineGroup[] {
  const all = rows.filter((row) => machineMatchesQuery(row, query, projectsOf(row))).map((row) => ({ value: row.key, label: row.name, row }));
  if (query.trim().length > 0 || rows.length <= MAX_RECENT_NEW_THREAD_MACHINES + 1) return all.length > 0 ? [{ value: "all", items: all }] : [];
  const byKey = new Map(rows.map((row) => [row.key, row] as const));
  const recent = recentKeys
    .map((key) => byKey.get(key))
    .filter((row): row is NewThreadMachineRow => row !== undefined && row.key !== THIS_MACHINE_KEY)
    .slice(0, MAX_RECENT_NEW_THREAD_MACHINES)
    .map((row) => ({ value: `recent:${row.key}`, label: row.name, row }));
  return recent.length > 0 ? [{ value: "recent", items: recent }, { value: "all", items: all }] : [{ value: "all", items: all }];
}

export function readRecentNewThreadMachines(): string[] {
  if (typeof window === "undefined") return [];
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(RECENT_NEW_THREAD_MACHINES_KEY) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    return [...new Set(parsed.filter((entry): entry is string => typeof entry === "string" && entry.length > 0))].slice(0, MAX_RECENT_NEW_THREAD_MACHINES);
  } catch {
    return [];
  }
}

/** Puts a picked machine first in Recent (the phone's recordRecentFleetMachine); this machine is always listed first instead. */
export function recordRecentNewThreadMachine(key: string): string[] {
  const current = readRecentNewThreadMachines();
  if (key === THIS_MACHINE_KEY) return current;
  const next = [key, ...current.filter((entry) => entry !== key)].slice(0, MAX_RECENT_NEW_THREAD_MACHINES);
  try {
    window.localStorage.setItem(RECENT_NEW_THREAD_MACHINES_KEY, JSON.stringify(next));
  } catch {
    // Storage may be unavailable or full; the pick itself still applies.
  }
  return next;
}

/** Minimal project metadata cached per machine so the picker can display titles and check active-project parity. */
export type MachineProjectSummary = Pick<WireProject, "id" | "title" | "workspaceRoot" | "repositoryIdentity" | "archivedAt" | "deletedAt">;

/** A machine's projects as the picker shows them (from get_machine_new_thread_options, this machine from its own feed). */
export type MachineProjectsEntry =
  | { readonly status: "loading"; readonly at: number }
  | { readonly status: "ready"; readonly at: number; readonly titles: ReadonlyArray<string>; readonly projects?: ReadonlyArray<MachineProjectSummary>; readonly addProject?: boolean }
  | { readonly status: "error"; readonly at: number };

/** A machine's list is asked again after this long (the host answers live; a project added there shows on the next open). */
export const MACHINE_PROJECTS_TTL_MS = 60_000;
/** At most this many machines are asked at once when the picker opens (a 100-machine fleet is 100 peer requests). */
export const MACHINE_PROJECTS_CONCURRENCY = 4;

let machineProjects: ReadonlyMap<string, MachineProjectsEntry> = new Map();
const machineProjectListeners = new Set<() => void>();
export const readMachineProjects = () => machineProjects;
export function subscribeMachineProjects(listener: () => void): () => void {
  machineProjectListeners.add(listener);
  return () => { machineProjectListeners.delete(listener); };
}
export function setMachineProjects(nodeId: string, entry: MachineProjectsEntry): void {
  const next = new Map(machineProjects);
  next.set(nodeId, entry);
  machineProjects = next;
  for (const listener of machineProjectListeners) listener();
}
export function __resetMachineProjectsForTests(): void {
  machineProjects = new Map();
  for (const listener of machineProjectListeners) listener();
}

/** Active project titles in the host's order (the remote options list, or this machine's projects feed). */
export function projectTitles(projects: ReadonlyArray<{ readonly title: string; readonly archivedAt?: string | null; readonly deletedAt?: string | null }>): string[] {
  return projects.filter((p) => !p.archivedAt && !p.deletedAt).map((p) => p.title);
}

type ProjectsAnswer =
  | ReadonlyArray<MachineProjectSummary>
  | { readonly projects: ReadonlyArray<MachineProjectSummary>; readonly addProject?: boolean }
  | null;
interface ProjectsRequest {
  readonly machine: MachineRef;
  readonly loading: MachineProjectsEntry;
  readonly fetchProjects: (machine: MachineRef) => Promise<ProjectsAnswer>;
  readonly now: () => number;
  readonly done: () => void;
}
/** One queue for every opening of the list, so the limit holds across them. */
const projectsQueue: ProjectsRequest[] = [];
let projectsInFlight = 0;

function pumpProjectsQueue(): void {
  while (projectsInFlight < MACHINE_PROJECTS_CONCURRENCY) {
    const request = projectsQueue.shift();
    if (request === undefined) return;
    projectsInFlight += 1;
    const finish = (entry: MachineProjectsEntry) => {
      // A newer answer (the chosen machine's own options, or a later asking) wins over this one.
      if (machineProjects.get(request.machine.nodeId) === request.loading) setMachineProjects(request.machine.nodeId, entry);
      projectsInFlight -= 1;
      request.done();
      pumpProjectsQueue();
    };
    request.fetchProjects(request.machine).then(
      (answer) => {
        if (answer === null) {
          finish({ status: "error", at: request.now() });
          return;
        }
        const projects: ReadonlyArray<MachineProjectSummary> = "projects" in answer ? answer.projects : answer;
        const addProject = "projects" in answer ? answer.addProject : undefined;
        finish({
          status: "ready",
          at: request.now(),
          titles: projectTitles(projects),
          projects: projects.filter((p) => !p.archivedAt && !p.deletedAt),
          ...(addProject === undefined ? {} : { addProject }),
        });
      },
      () => finish({ status: "error", at: request.now() }),
    );
  }
}

/**
 * Asks each listed machine that can take a thread for its projects, unless it answered within the TTL or is being asked,
 * at most MACHINE_PROJECTS_CONCURRENCY at a time across every caller. A failed answer shows no project line (the row keeps
 * its status). Resolves when this call's machines have answered.
 */
export function loadMachineProjects(
  machines: ReadonlyArray<MachineRef>,
  fetchProjects: (machine: MachineRef) => Promise<ProjectsAnswer>,
  now: () => number = Date.now,
): Promise<void> {
  const due = machines.filter((machine) => {
    const entry = machineProjects.get(machine.nodeId);
    if (entry === undefined) return true;
    if (entry.status === "loading") return false;
    const ttl = entry.status === "error" ? 5_000 : MACHINE_PROJECTS_TTL_MS;
    return now() - entry.at >= ttl;
  });
  const answered = due.map((machine) => new Promise<void>((done) => {
    const loading: MachineProjectsEntry = { status: "loading", at: now() };
    setMachineProjects(machine.nodeId, loading);
    projectsQueue.push({ machine, loading, fetchProjects, now, done });
  }));
  pumpProjectsQueue();
  return Promise.all(answered).then(() => undefined);
}

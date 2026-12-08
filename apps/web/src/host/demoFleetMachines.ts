// A fake multi-machine fleet for the new thread's Run on picker (lane goat2_ts_composer_machine_picker): the screen test,
// the e2e screenshots and the dev web build's ?fake=machine-picker scene. Each machine shows one status a person must tell
// apart: this machine, a busy one, one under load, one that needs you, offline, switched off, and enough machines for Recent.
import type { DirectoryBrowse, FleetMachine, FleetSnapshot, HostPressureLevel, MachineNewThreadOptions, Project, ServerProviderEntry } from "@goat2/contracts-rs";

const AT = "2026-12-03T00:00:00Z";
const GIB = 2 ** 30;

function sample(level: HostPressureLevel, running: number, waiting: number): NonNullable<FleetMachine["sample"]> {
  return {
    cpuPercent: 40, memoryUsedBytes: 8 * GIB, memoryTotalBytes: 16 * GIB, loadPerCore: 0.4,
    disk: { level: "ok", since: AT, availableBytes: 400 * GIB, totalBytes: 1000 * GIB }, maxThreads: null, heavySlots: 0,
    pressure: { level, since: AT, reasons: [], loadPerCore: 0.4, eventLoopDelayMs: null },
    admission: { running, waiting, waitingThreadIds: [], maxRuns: null },
  };
}

function online(nodeId: string, name: string, level: HostPressureLevel, running: number, attention: number, waiting = 0): FleetMachine {
  return { status: { machine: { nodeId, name }, state: "online", path: "relay" }, cached: false, sample: sample(level, running, waiting), work: { running, attention, agents: [] } };
}

export function demoFleetSnapshot(): FleetSnapshot {
  return {
    machines: [
      { status: { machine: { nodeId: "demo-local", name: "This Mac" }, state: "online" }, cached: false, sample: sample("ok", 1, 0) },
      online("studio-node", "Mac Studio", "ok", 3, 0),
      online("mini-node", "Mac mini", "elevated", 0, 0),
      online("cc-01", "cc-01", "ok", 1, 2),
      online("cc-07", "cc-07", "critical", 4, 0, 2),
      { status: { machine: { nodeId: "lidge", name: "lidge" }, state: "offline", path: "relay", lastSeenAt: "2026-12-02T10:00:00Z" }, cached: true },
      { status: { machine: { nodeId: "air", name: "MacBook Air" }, state: "goat_off", path: "direct" }, cached: true },
    ],
  };
}

/** goat is the same GitHub repository on every machine that has it (one repository identity, other folders). */
const GOAT_REPOSITORY: NonNullable<Project["repositoryIdentity"]> = {
  canonicalKey: "github.com/goat-si/goat",
  provider: "github", owner: "goat-si", name: "goat",
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: "git@github.com:goat-si/goat.git" },
};

function project(id: string, root: string): Project {
  return { id, title: id, workspaceRoot: root, ...(id === "goat" ? { repositoryIdentity: GOAT_REPOSITORY } : {}), defaultModelSelection: null, scripts: [], createdAt: AT, updatedAt: AT, deletedAt: null };
}

/** This machine's projects (the projects feed). */
export function demoLocalProjects(): Project[] {
  return [project("goat", "/Users/jun/code/goat"), project("notes", "/Users/jun/notes")];
}

/** What each online machine answers to get_machine_new_thread_options. Every machine takes Add project from here
 * (lane RP) except Mac mini, which runs an older GOAT 2 (the relaying host leaves addProject out). */
export function demoMachineOptions(providers: ServerProviderEntry[]): Record<string, MachineNewThreadOptions> {
  return {
    "studio-node": { projects: [project("goat", "/Users/jun/Developer/goat"), project("remote-api", "/Users/jun/remote-api")], providers, worktreeProjectIds: ["goat"], addProject: true },
    "mini-node": { projects: [project("site", "/Users/jun/site")], providers, worktreeProjectIds: [] },
    "cc-01": { projects: [project("goat", "/home/ubuntu/goat")], providers, worktreeProjectIds: ["goat"], addProject: true },
    "cc-07": { projects: [], providers, worktreeProjectIds: [], addProject: true },
  };
}

/** Lane RP: each machine's folders for Add project's browse (browse_directory with `machine`), by typed path. */
export function demoMachineBrowse(): Record<string, Record<string, DirectoryBrowse>> {
  const home = (root: string): Record<string, DirectoryBrowse> => ({
    "~/": { parentPath: root, entries: [{ name: "Developer", fullPath: root + "/Developer" }] },
    "~/Developer/": { parentPath: root + "/Developer", entries: [{ name: "api", fullPath: root + "/Developer/api" }, { name: "web", fullPath: root + "/Developer/web" }] },
    "~/Developer/api/": { parentPath: root + "/Developer/api", entries: [] },
    "~/Developer/web/": { parentPath: root + "/Developer/web", entries: [] },
  });
  return { "cc-07": home("/home/ubuntu"), "cc-01": home("/home/ubuntu"), "studio-node": home("/Users/jun") };
}

/** Scene "artifacts-fleet" (ART-UX): this machine and the seven machines of fakeArtifacts.ts DEMO_ARTIFACT_FLEET; the
 * flicker check flips some of them offline and back while their artifact lists arrive. */
export function demoArtifactFleetSnapshot(offline: readonly string[] = []): FleetSnapshot {
  const names: ReadonlyArray<readonly [string, string]> = [["fleet-a", "Atlas"], ["fleet-b", "Birch"], ["fleet-c", "Cedar"], ["fleet-d", "Dune"], ["fleet-e", "Elm"], ["fleet-f", "Fjord"], ["fleet-g", "Grove"]];
  return {
    machines: [
      { status: { machine: { nodeId: "demo-local", name: "This Mac" }, state: "online" }, cached: false, sample: sample("ok", 1, 0) },
      ...names.map(([nodeId, name]): FleetMachine => offline.includes(nodeId)
        ? { status: { machine: { nodeId, name }, state: "offline", path: "relay", lastSeenAt: AT }, cached: true }
        : online(nodeId, name, "ok", 0, 0)),
    ],
  };
}

// Races the S2 light check found (lane goat2_ts_composer_machine_picker S3): a carried project across two quick machine
// switches, a late picker answer overwriting a newer one, and the request limit across two openings of the list.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { MachineRef, Project } from "@goat2/contracts-rs";
import { ProjectId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { __resetNewThreadDraftForTests, newThreadProject, setGoat2HostProjects, setRemoteNewThreadOptions, targetNewThread, targetNewThreadMachine } from "./newThreadDraft";
import { __resetMachineProjectsForTests, loadMachineProjects, MACHINE_PROJECTS_CONCURRENCY, readMachineProjects, setMachineProjects } from "./newThreadMachines";

const AT = "2026-12-05T00:00:00Z";
const project = (id: string, root: string): Project => ({ id, title: id, workspaceRoot: root, defaultModelSelection: null, scripts: [], createdAt: AT, updatedAt: AT, deletedAt: null });
const machine = (nodeId: string): MachineRef => ({ nodeId, name: nodeId });

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => { resolve = r; });
  return { promise, resolve };
}

beforeEach(() => { __resetNewThreadDraftForTests(); __resetMachineProjectsForTests(); });
afterEach(() => { __resetNewThreadDraftForTests(); __resetMachineProjectsForTests(); });

describe("new thread machine switch", () => {
  it("keeps the project when the person switches machine again before the first machine answered", () => {
    setGoat2HostProjects([project("goat", "/local/goat")]);
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("goat") });
    targetNewThreadMachine(machine("b"));
    targetNewThreadMachine(machine("c"));
    setRemoteNewThreadOptions(machine("c"), [project("goat", "/c/goat")], [], []);
    expect(newThreadProject().workspaceRoot).toBe("/c/goat");
  });

  it("drops the carried project once the person chose No project on the first machine", () => {
    setGoat2HostProjects([project("goat", "/local/goat")]);
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("goat") });
    targetNewThreadMachine(machine("b"));
    setRemoteNewThreadOptions(machine("b"), [project("goat", "/b/goat")], [], []);
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("goat2-no-project") }, null, true);
    targetNewThreadMachine(machine("c"));
    setRemoteNewThreadOptions(machine("c"), [project("goat", "/c/goat")], [], []);
    expect(newThreadProject().title).toBe("No project");
  });
});

describe("machine projects for the picker", () => {
  it("never lets a late picker answer replace a newer one", async () => {
    const late = deferred<Project[] | null>();
    const loading = loadMachineProjects([machine("b")], () => late.promise);
    setMachineProjects("b", { status: "ready", at: Date.now(), titles: ["goat"] });
    late.resolve(null);
    await loading;
    expect(readMachineProjects().get("b")).toMatchObject({ status: "ready", titles: ["goat"] });
  });

  it("asks at most four machines at once, also across two openings of the list", async () => {
    let active = 0;
    let peak = 0;
    const pending: Array<() => void> = [];
    const fetchProjects = () => new Promise<Project[]>((resolve) => {
      active += 1;
      peak = Math.max(peak, active);
      pending.push(() => { active -= 1; resolve([]); });
    });
    const first = loadMachineProjects(["a1", "a2", "a3", "a4", "a5"].map(machine), fetchProjects);
    const second = loadMachineProjects(["b1", "b2", "b3"].map(machine), fetchProjects);
    while (pending.length > 0 || active > 0) {
      await Promise.resolve();
      pending.shift()?.();
      await new Promise((r) => setTimeout(r, 0));
    }
    await Promise.all([first, second]);
    expect(peak).toBeLessThanOrEqual(MACHINE_PROJECTS_CONCURRENCY);
    expect([...readMachineProjects().values()].every((entry) => entry.status === "ready")).toBe(true);
    expect(readMachineProjects().size).toBe(8);
  });
});

import { describe, expect, it } from "vitest";
import type { ProjectCardPage, ProjectCardRequest } from "@goat2/contracts-rs";
import { ProjectCardPager, type ProjectPageAnswer } from "./projectPages.ts";

const launch = (overrides: Partial<ProjectCardPage> = {}): ProjectCardPage => ({
  projectId: null, before: "cursor-1", totalCount: 1344, remaining: 1334, parentThreadId: "launcher", ...overrides,
});

describe("ProjectCardPager launch pages", () => {
  it("counts a launcher's unsent threads and pages them with a children read", async () => {
    const requests: ProjectCardRequest[] = [];
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      return { cards: [], pages: [launch({ before: "cursor-2", remaining: 1309 })] };
    }, () => undefined);
    pager.replace([launch(), { projectId: "p", before: "x", totalCount: 30, remaining: 20 }]);
    expect(pager.launchPage("launcher")?.totalCount).toBe(1344);
    expect(pager.launchPage("launcher", "peer")).toBeUndefined();
    expect(pager.launchPage("other")).toBeUndefined();
    await expect(pager.nextChildren("launcher")).resolves.toBe(true);
    expect(requests).toEqual([{ kind: "children", parentThreadId: "launcher", before: "cursor-1" }]);
    expect(pager.launchPage("launcher")).toMatchObject({ before: "cursor-2", remaining: 1309, loading: false });
    // The project window of the same machine is a different scope and stays as it was.
    expect(pager.getSnapshot().find((page) => page.projectId === "p")?.remaining).toBe(20);
  });

  it("names the machine of a remote launcher and never pages a launch page as a project", async () => {
    const requests: ProjectCardRequest[] = [];
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      return { cards: [], pages: [launch({ nodeId: "peer", before: null, remaining: 0 })] };
    }, () => undefined);
    pager.replace([launch({ nodeId: "peer" })], "peer");
    await expect(pager.next(launch({ nodeId: "peer" }))).resolves.toBe(false);
    await expect(pager.nextChildren("launcher", "peer")).resolves.toBe(true);
    expect(requests).toEqual([{ kind: "children", parentThreadId: "launcher", nodeId: "peer", before: "cursor-1" }]);
    await expect(pager.nextChildren("launcher", "peer")).resolves.toBe(false);
  });
  it("keeps launch pages out of the project snapshot, so project readers never page them", async () => {
    const pager = new ProjectCardPager(async () => ({ cards: [], pages: [launch({ before: "cursor-2", remaining: 5 })] }), () => undefined);
    const project = { projectId: "p", before: "x", totalCount: 30, remaining: 20 };
    pager.replace([project, launch()]);
    expect(pager.getSnapshot().map((page) => page.projectId)).toEqual(["p"]);
    expect(pager.getLaunchSnapshot().map((page) => page.parentThreadId)).toEqual(["launcher"]);
    expect(pager.partial).toBe(true);
    const projects = pager.getSnapshot();
    await pager.nextChildren("launcher");
    expect(pager.getSnapshot()).toBe(projects);
    expect(pager.launchPage("launcher")?.remaining).toBe(5);
  });
});

describe("ProjectCardPager fleet list pages (100-machine scale)", () => {
  it("pages all threads and per-machine threads across 100 machines without mutating project or launch snapshots", async () => {
    const requests: ProjectCardRequest[] = [];
    const accepted: string[] = [];
    const makeCard = (nodeId: string, id: string) => ({
      id,
      machine: { nodeId, name: nodeId },
    }) as unknown as ProjectPageAnswer["cards"][number];

    let call = 0;
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      call += 1;
      if (call === 1) {
        return {
          cards: [makeCard("node-100", "m100-t0199")],
          pages: [{ projectId: null, nodeId: "node-100", before: "cur-1", totalCount: 200, remaining: 150 }],
        };
      }
      return {
        cards: [makeCard("node-100", "m100-t0000")],
        pages: [{ projectId: null, nodeId: "node-100", before: null, totalCount: 200, remaining: 0 }],
      };
    }, (cards) => {
      for (const c of cards) accepted.push(`${c.machine?.nodeId}:${c.id}`);
    });

    const project = { projectId: "p", before: "x", totalCount: 200, remaining: 190 };
    pager.replace([project]);
    const projectsBefore = pager.getSnapshot();
    const launchesBefore = pager.getLaunchSnapshot();

    await expect(pager.list({ nodeId: "node-100", status: "all", limit: 50 })).resolves.toBe(true);
    expect(requests[0]).toEqual({ kind: "list", nodeId: "node-100", status: "all", limit: 50 });
    expect(pager.getListSnapshot()).toMatchObject({
      totalCount: 200,
      remaining: 150,
      loading: false,
      failed: false,
      request: { kind: "list", nodeId: "node-100", status: "all", limit: 50, before: "cur-1" },
    });
    expect(pager.getSnapshot()).toBe(projectsBefore);
    expect(pager.getLaunchSnapshot()).toBe(launchesBefore);

    await expect(pager.moreListResults()).resolves.toBe(true);
    expect(requests[1]).toEqual({ kind: "list", nodeId: "node-100", status: "all", limit: 50, before: "cur-1" });
    expect(pager.getListSnapshot()).toMatchObject({ totalCount: 200, remaining: 0, loading: false, failed: false });
    await expect(pager.moreListResults()).resolves.toBe(false);
    expect(accepted).toEqual(["node-100:m100-t0199", "node-100:m100-t0000"]);

    pager.clearList();
    expect(pager.getListSnapshot()).toBeNull();
  });
});

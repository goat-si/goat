// C5-15: the demo host serves the UI's project commands against its in-memory projects and sends the
// projects feed again after each change (create_project, update_project, delete_project, open_project_folder).
import { expect, it } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld, withProjectScripts } from "./demoWorld.ts";
import type { ClientFrame, CommandResult, HostFrame } from "./wire.ts";

const NOW = "2026-11-30T09:00:00.000Z";
const tick = () => new Promise((r) => setTimeout(r, 5));

async function setup() {
  const host = new FakeHost(withProjectScripts(demoWorld()), { now: () => NOW });
  const frames: HostFrame[] = [];
  host.onFrame((f) => frames.push(f));
  await tick();
  host.send({ type: "subscribe_projects", subId: "p" });
  host.send({ type: "subscribe_cards", subId: "c", after: null });
  await tick();
  const send = async (frame: ClientFrame) => { host.send(frame); await tick(); };
  const result = (reqId: string) => frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === reqId);
  const feeds = () => frames.flatMap((f) => (f.type === "projects" ? [f.projects] : []));
  const latest = (): Project[] => feeds().at(-1) ?? [];
  return { host, frames, send, result, feeds, latest };
}

it("creates a project, sends it on the projects feed and replays the result for the same key", async () => {
  const { host, frames, send, result, feeds, latest } = await setup();
  const create = { type: "create_project", reqId: "c1", clientRequestId: "create", title: "notes", workspaceRoot: "/Users/demo/notes", defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } } as const;
  await send(create);
  const created = result("c1")?.value?.projectCreated;
  expect(created).toMatchObject({ title: "notes", workspaceRoot: "/Users/demo/notes", defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" }, scripts: [], createdAt: NOW, deletedAt: null });
  expect(latest().map((p) => p.id)).toEqual(["web-dashboard", "api-server", created!.id]);
  const feedCount = feeds().length;

  await send({ ...create, reqId: "c2" });
  expect(result("c2")?.value).toMatchObject({ projectCreated: { id: created!.id }, deduped: true });
  await send({ ...create, reqId: "c3", title: "SECRET_SENTINEL" });
  expect(result("c3")?.error?.reason).toBe("idempotency_conflict");
  expect(feeds()).toHaveLength(feedCount);
  expect(JSON.stringify(frames.filter((f) => f.type === "command_result"))).not.toContain("SECRET_SENTINEL");

  // A folder another live project already has is refused (v1 ProjectConflictError).
  await send({ type: "create_project", reqId: "c4", clientRequestId: "again", title: "again", workspaceRoot: "/Users/demo/notes/" });
  expect(result("c4")?.error).toMatchObject({ code: "conflict", reason: "project_conflict" });
  expect(feeds()).toHaveLength(feedCount);
  host.close();
});

it("updates a project with v1's nullable fields and refuses a missing one", async () => {
  const { host, send, result, latest } = await setup();
  await send({ type: "update_project", reqId: "u1", clientRequestId: "update", projectId: "web-dashboard", title: "Dashboard", pinned: true, archived: true, defaultThreadEnvMode: "worktree" });
  const project = result("u1")?.value?.project;
  expect(project).toMatchObject({ id: "web-dashboard", title: "Dashboard", hasCustomTitle: true, pinnedAt: NOW, archivedAt: NOW, defaultThreadEnvMode: "worktree", updatedAt: NOW });
  expect(latest().find((p) => p.id === "web-dashboard")).toEqual(project);

  await send({ type: "update_project", reqId: "u2", clientRequestId: "clear", projectId: "web-dashboard", pinned: false, archived: false, defaultThreadEnvMode: null });
  const cleared = result("u2")?.value?.project;
  expect(cleared?.pinnedAt).toBeUndefined();
  expect(cleared?.archivedAt).toBeUndefined();
  expect(cleared?.defaultThreadEnvMode).toBeUndefined();
  expect(cleared?.title).toBe("Dashboard");

  await send({ type: "update_project", reqId: "u3", clientRequestId: "missing", projectId: "nope", title: "x" });
  expect(result("u3")?.error).toMatchObject({ code: "not_found", reason: "project_not_found" });
  host.close();
});

it("deletes a project with threads only when forced, and leaves the feed without it", async () => {
  const { host, frames, send, result, latest } = await setup();
  await send({ type: "delete_project", reqId: "d1", clientRequestId: "delete", projectId: "web-dashboard" });
  expect(result("d1")?.error).toMatchObject({ code: "failed_precondition", reason: "project_not_empty" });
  expect(latest().map((p) => p.id)).toContain("web-dashboard");
  expect(host.world.threads["t-copy"]).toBeDefined();

  await send({ type: "delete_project", reqId: "d2", clientRequestId: "force", projectId: "web-dashboard", force: true });
  expect(result("d2")?.value?.project).toMatchObject({ id: "web-dashboard", deletedAt: NOW });
  expect(latest().map((p) => p.id)).toEqual(["api-server"]);
  for (const id of ["t-auth", "t-csv", "t-copy"]) {
    expect(host.world.threads[id]).toBeUndefined();
    expect(frames.filter((f) => f.type === "card_removed" && f.threadId === id)).toHaveLength(1);
  }
  expect(host.world.threads["t-cron"]).toBeDefined();

  // A deleted project is gone: a second delete under a new key does not find it.
  await send({ type: "delete_project", reqId: "d3", clientRequestId: "again", projectId: "web-dashboard", force: true });
  expect(result("d3")?.error?.reason).toBe("project_not_found");

  // Without threads no force is needed.
  await send({ type: "create_project", reqId: "c", clientRequestId: "create", title: "empty", workspaceRoot: "/Users/demo/empty" });
  const id = result("c")!.value!.projectCreated!.id;
  await send({ type: "delete_project", reqId: "d4", clientRequestId: "empty", projectId: id });
  expect(result("d4")?.value?.project?.deletedAt).toBe(NOW);
  host.close();
});

it("opens a folder as its existing project, or adds one titled after the folder", async () => {
  const { host, send, result, feeds, latest } = await setup();
  await send({ type: "update_project", reqId: "a", clientRequestId: "archive", projectId: "web-dashboard", archived: true });
  const before = feeds().length;

  // Same folder after trimming whitespace and trailing separators (v1 normalizeProjectPathForComparison):
  // the existing project, unarchived as v1's open-workspace does.
  await send({ type: "open_project_folder", reqId: "o1", clientRequestId: "open-existing", workspaceRoot: " ~/Developer/web-dashboard/ " });
  expect(result("o1")?.value?.projectOpened).toMatchObject({ created: false, project: { id: "web-dashboard" } });
  expect(result("o1")?.value?.projectOpened?.project.archivedAt).toBeUndefined();
  expect(feeds()).toHaveLength(before + 1);

  // An open, unarchived project changes nothing and sends no feed.
  await send({ type: "open_project_folder", reqId: "o2", clientRequestId: "open-api", workspaceRoot: "~/Developer/api-server" });
  expect(result("o2")?.value?.projectOpened).toMatchObject({ created: false, project: { id: "api-server" } });
  expect(feeds()).toHaveLength(before + 1);

  // A new folder: a new project titled after its last path segment (v1 inferProjectTitleFromPath).
  await send({ type: "open_project_folder", reqId: "o3", clientRequestId: "open-new", workspaceRoot: "/Users/demo/Developer/new-app/" });
  const opened = result("o3")?.value?.projectOpened;
  expect(opened).toMatchObject({ created: true, project: { title: "new-app", workspaceRoot: "/Users/demo/Developer/new-app", defaultModelSelection: null, scripts: [] } });
  expect(latest().at(-1)).toEqual(opened?.project);

  // Its retry replays the answer; the same folder under a new key finds the project it made.
  await send({ type: "open_project_folder", reqId: "o4", clientRequestId: "open-new", workspaceRoot: "/Users/demo/Developer/new-app/" });
  expect(result("o4")?.value).toMatchObject({ projectOpened: { created: true, project: { id: opened?.project.id } }, deduped: true });
  await send({ type: "open_project_folder", reqId: "o5", clientRequestId: "open-new-2", workspaceRoot: "/Users/demo/Developer/new-app" });
  expect(result("o5")?.value?.projectOpened).toMatchObject({ created: false, project: { id: opened?.project.id } });
  host.close();
});

// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { V1I18n } from "../i18n.tsx";
import { movableProjects, ProjectMoveDialog, type MoveCard } from "./projectMove.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const project = (id: string, title: string, extra: Partial<Project> = {}) =>
  ({ id, title, workspaceRoot: "/repos/" + id, scripts: [], createdAt: "", updatedAt: "", deletedAt: null, ...extra }) as unknown as Project;
const projects = [project("b", "Beta"), project("a", "Alpha"), project("x", "Gone", { archivedAt: "2026-12-01T00:00:00Z" })];
const card = { id: "t1", title: "Fix login", projectId: "a", status: "idle" } as unknown as MoveCard;

let root: Root | null = null;
afterEach(() => { act(() => root?.unmount()); root = null; document.body.innerHTML = ""; });
function show(over: Partial<MoveCard>, answer: object = { ok: true }) {
  const command = vi.fn(async () => answer);
  const onClose = vi.fn();
  const element = document.body.appendChild(document.createElement("div"));
  root = createRoot(element);
  act(() => root?.render(<V1I18n><ProjectMoveDialog client={{ command, watchProjects: vi.fn() } as never} card={{ ...card, ...over }} feed={{ projects, unavailable: null }} onClose={onClose} /></V1I18n>));
  const click = (target: string) => act(async () => { document.querySelector<HTMLElement>('[data-project-move-target="' + target + '"]')?.click(); });
  return { command, onClose, click };
}

describe("ProjectMoveDialog", () => {
  it("lists live projects by name", () => {
    expect(movableProjects(projects, "").map((p) => p.title)).toEqual(["Alpha", "Beta"]);
    expect(movableProjects(projects, "/repos/b").map((p) => p.id)).toEqual(["b"]);
  });
  it("moves to another project on the thread's own machine", async () => {
    const machine = { nodeId: "n1", name: "studio" };
    const { command, onClose, click } = show({ machine });
    await click("b");
    expect(command).toHaveBeenCalledWith({ type: "set_thread_project", threadId: "t1", projectId: "b", machine });
    expect(onClose).toHaveBeenCalledOnce();
  });
  it("takes a thread out of its project with an explicit null", async () => {
    const { command, click } = show({});
    await click("none");
    expect(command).toHaveBeenCalledWith({ type: "set_thread_project", threadId: "t1", projectId: null });
  });
  it("moves again to the project it is in, for side chats left behind", async () => {
    const { command, onClose, click } = show({});
    await click("a");
    expect(command).toHaveBeenCalledWith({ type: "set_thread_project", threadId: "t1", projectId: "a" });
    expect(onClose).toHaveBeenCalledOnce();
  });
  it("stays open and says why when the host refuses", async () => {
    const { onClose, click } = show({}, { ok: false, error: { message: "Project is archived." } });
    await click("b");
    expect(onClose).not.toHaveBeenCalled();
    expect(document.querySelector('[role="alert"]')?.textContent).toBe("Project is archived.");
  });
  it("offers no move for a running thread or one in a worktree", () => {
    show({ status: "running" });
    expect(document.querySelector("[data-project-move-blocked]")).not.toBeNull();
    expect(document.querySelector("[data-project-move-target]")).toBeNull();
  });
});

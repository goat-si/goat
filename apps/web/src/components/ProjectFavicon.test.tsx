// @vitest-environment jsdom
// GOAT 2 project icon (owner 2026-12-11): the coloured T3 "[G2]" monogram of the title is retired. A project shows the
// icon a person chose, else its repository logo, else a neutral folder.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { ProjectFavicon, projectLogoResource, type ProjectFaviconProject } from "./ProjectFavicon.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const mounted: Array<() => void> = [];
afterEach(() => mounted.splice(0).forEach((unmount) => unmount()));

function render(project: ProjectFaviconProject) {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<ProjectFavicon project={project} className="size-4" />));
  mounted.push(() => act(() => root.unmount()));
  return container;
}
const project = (over: Partial<ProjectFaviconProject> = {}): ProjectFaviconProject => ({
  environmentId: GOAT2_ENVIRONMENT_ID, title: "goat2", workspaceRoot: "/Users/you/goat2", faviconPath: null, projectIcon: null, ...over,
}) as ProjectFaviconProject;

describe("ProjectFavicon", () => {
  it("draws a neutral folder, never a coloured monogram of the title, while no logo is shown", () => {
    const container = render(project());
    expect(container.querySelector('[data-project-icon="folder"] svg')).not.toBeNull();
    expect(container.textContent).toBe("");
    expect(container.querySelector("text")).toBeNull();
  });

  it("keeps a monogram or emoji the person chose", () => {
    expect(render(project({ projectIcon: { kind: "monogram", text: "Q7", color: "violet" } })).textContent).toBe("Q7");
    expect(render(project({ projectIcon: { kind: "emoji", emoji: "🐐" } })).textContent).toBe("🐐");
  });

  it("draws a symbol the person chose in its colour", () => {
    const container = render(project({ projectIcon: { kind: "lucide", name: "rocket", color: "rose" } as never }));
    expect(container.querySelector('[data-project-icon="symbol"] svg')).not.toBeNull();
    expect(container.querySelector('[data-project-icon="folder"]')).toBeNull();
  });

  it("asks this machine's workspace for the logo, with the project's own faviconPath; another machine keeps the folder", () => {
    expect(projectLogoResource(project())).toEqual({ _tag: "project-favicon", cwd: "/Users/you/goat2" });
    expect(projectLogoResource(project({ faviconPath: "brand/logo.svg" as never }))).toEqual({ _tag: "project-favicon", cwd: "/Users/you/goat2", path: "brand/logo.svg" });
    expect(projectLogoResource(project({ environmentId: EnvironmentId.make("studio") }))).toBeNull();
    expect(projectLogoResource(project({ workspaceRoot: "  " }))).toBeNull();
  });
});

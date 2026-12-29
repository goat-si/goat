import { describe, expect, it } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { projectLogoResource, type ProjectFaviconProject } from "./ProjectFavicon.tsx";

const project = (over: Partial<ProjectFaviconProject> = {}): ProjectFaviconProject => ({
  environmentId: GOAT2_ENVIRONMENT_ID, title: "goat2", workspaceRoot: "/Users/you/goat2", faviconPath: null, projectIcon: null, ...over,
}) as ProjectFaviconProject;

describe("ProjectFavicon", () => {
  it("asks this machine's workspace for the logo, with the project's own faviconPath; another machine keeps the folder", () => {
    expect(projectLogoResource(project())).toEqual({ _tag: "project-favicon", cwd: "/Users/you/goat2" });
    expect(projectLogoResource(project({ faviconPath: "brand/logo.svg" as never }))).toEqual({ _tag: "project-favicon", cwd: "/Users/you/goat2", path: "brand/logo.svg" });
    expect(projectLogoResource(project({ environmentId: EnvironmentId.make("studio") }))).toBeNull();
    expect(projectLogoResource(project({ workspaceRoot: "  " }))).toBeNull();
  });
});

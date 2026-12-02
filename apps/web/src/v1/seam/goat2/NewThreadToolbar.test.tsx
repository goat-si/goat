// @vitest-environment jsdom
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, expect, it, vi } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { ProjectId } from "@goat/contracts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { NewThreadToolbar } from "./NewThreadToolbar";
import { __resetNewThreadDraftForTests, setGoat2HostProjects, targetNewThread } from "./newThreadDraft";

vi.mock("../../components/BranchToolbar", () => ({ BranchToolbar: () => <span>Workspace controls</span> }));
afterEach(() => __resetNewThreadDraftForTests());

it("states when an active host project cannot be decoded", () => {
  setGoat2HostProjects([{ id: "invalid", title: "", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: "2026-11-01T00:00:00Z", updatedAt: "2026-11-01T00:00:00Z" } as Project]);
  expect(renderToStaticMarkup(<NewThreadToolbar />)).toContain("Project details unavailable");
});

it("states when the selected project is invalid even if another project is valid", () => {
  const base = { workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: "2026-11-01T00:00:00Z", updatedAt: "2026-11-01T00:00:00Z" };
  setGoat2HostProjects([{ ...base, id: "valid", title: "Valid" }, { ...base, id: "invalid", title: "" }] as Project[]);
  targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("invalid") });
  expect(renderToStaticMarkup(<NewThreadToolbar />)).toContain("Project details unavailable");
});

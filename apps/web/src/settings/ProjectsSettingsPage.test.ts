import { describe, expect, it } from "vitest";
import { projectRemovalQuestion } from "./ProjectsSettingsPage.tsx";

describe("project removal confirmation", () => {
  it("identifies the project and explains the irreversible removal", () => {
    const question = projectRemovalQuestion("Dashboard");
    expect(question).toContain('Remove project "Dashboard" and delete its threads?');
    expect(question).toContain("archived threads are deleted");
    expect(question).toContain("not the files on disk");
    expect(question).toContain("cannot be undone");
  });
});

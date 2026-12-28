// Shared vectors with the phones: crates/goat2-client-core/tests/project_sections_golden.rs runs the same file through
// project_sections.
import { describe, expect, it } from "vitest";
import vectors from "../../../../crates/goat2-client-core/tests/fixtures/project-sections.json";
import { sectionsOnWeb, type SectionVector } from "./testing/projectSectionVectors.ts";

describe("the projects of the sidebar, as the phones list them", () => {
  it.each(vectors.cases)("$name", ({ expected, ...vector }) => {
    for (const { projectOrder, threadOrder, sections } of expected) {
      expect(sectionsOnWeb(vector as SectionVector, projectOrder as "updated_at", threadOrder as "updated_at")).toEqual(sections);
    }
  });
});

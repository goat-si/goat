// Shared golden vectors with crates/goat2-host-diagnostics: its tests/fixtures/report-text.json runs here and in Rust through
// src/problem_report_tests.rs.
import { describe, expect, it } from "vitest";
import { openSharedGolden } from "../testing/sharedGolden.test-utils.ts";
import { cleanReportText } from "./reportText.ts";

interface Vectors {
  readonly cases: ReadonlyArray<{ readonly text: string; readonly scrubbed: string }>;
}

const { value } = await openSharedGolden<Vectors>("../goat2-host-diagnostics/tests/fixtures/report-text.json");

describe("cleanReportText", () => {
  it.each(value.cases)("$text", ({ text, scrubbed }) => {
    const once = cleanReportText(text).text;
    expect(once).toBe(scrubbed);
    expect(cleanReportText(once).text).toBe(scrubbed);
  });
});

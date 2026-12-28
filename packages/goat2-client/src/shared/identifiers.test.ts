// Shared golden vectors with crates/goat2-secret-redaction: its tests/fixtures/identifiers.json runs here and in Rust
// through src/identifiers_tests.rs.
import { describe, expect, it } from "vitest";
import { openSharedGolden } from "../testing/sharedGolden.test-utils.ts";
import { scrubIdentifiers } from "./identifiers.ts";

interface Vectors {
  readonly cases: ReadonlyArray<{ readonly text: string; readonly scrubbed: string }>;
}

const { value } = await openSharedGolden<Vectors>("../goat2-secret-redaction/tests/fixtures/identifiers.json");

describe("scrubIdentifiers", () => {
  it.each(value.cases)("$text", ({ text, scrubbed }) => {
    const once = scrubIdentifiers(text);
    expect(once.text).toBe(scrubbed);
    expect(scrubIdentifiers(once.text)).toEqual({ text: scrubbed, replaced: 0 });
  });
});

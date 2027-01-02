import { describe, expect, it } from "vitest";
import fixtures from "../fixtures.json" with { type: "json" };
import { isSensitiveField, redactDiagnosticText, redactText } from "../src/index.ts";

type RawTextCase = {
  readonly input?: string;
  readonly inputParts?: readonly string[];
  readonly output?: string;
  readonly outputParts?: readonly string[];
};

function resolveTextField(
  direct: string | undefined,
  parts: readonly string[] | undefined,
  fieldName: string,
): string {
  const hasDirect = direct !== undefined;
  const hasParts = parts !== undefined;
  if (hasDirect === hasParts) {
    throw new Error(`fixture must specify exactly one of ${fieldName} or ${fieldName}Parts`);
  }
  if (parts !== undefined) {
    if (parts.length === 0) {
      throw new Error(`fixture ${fieldName}Parts must not be empty`);
    }
    return parts.join("");
  }
  return direct!;
}

const resolveTextCase = (entry: RawTextCase) => ({
  input: resolveTextField(entry.input, entry.inputParts, "input"),
  output: resolveTextField(entry.output, entry.outputParts, "output"),
});

const textFixtures = (fixtures.texts as readonly RawTextCase[]).map(resolveTextCase);
const diagnosticTextFixtures = (fixtures.diagnosticTexts as readonly RawTextCase[]).map(
  resolveTextCase,
);

// The same fixtures run through the Rust engine (crates/goat2-secret-redaction).
describe("shared redaction fixtures", () => {
  it.each(fixtures.fields)("field %#", ({ field, sensitive }) => {
    expect(isSensitiveField(field)).toBe(sensitive);
  });
  it.each(textFixtures)("text %#", ({ input, output }) => {
    expect(redactText(input)).toBe(output);
  });
  it("masks every neighboring card despite overlapping candidates and IDs", () => {
    for (const prefix of fixtures.overlapPrefixes) for (const card of fixtures.overlapCards) {
      const output = redactText(`${prefix} ${card}`);
      expect(output.endsWith("[REDACTED]"), `${prefix} ${card}: ${output}`).toBe(true);
    }
  });
  // Review r3: every rule runs in linear time on adversarial input (a name class that matched
  // its own start character made the query rule quadratic: 60,000 "?" took 3.2 s).
  it.each([
    ["?", 200_000],
    ["&", 200_000],
    ['"', 200_000],
    ['"a":', 50_000],
    ["\n ", 100_000],
    [" eyJaaaaa.", 20_000],
    [" Bearer ", 20_000],
    ["4111 ", 50_000],
    ["visa2-4111 1111 1111 1112 ", 10_000],
    ["visa2-4111-1111-1111-1111-0000", 10_000],
    ["ref2-5555-4444-3337 4111 1111 1111 1111 ", 10_000],
    ["--password=4111 1111 1111 1111 ", 10_000],
    ["%41", 50_000],
    [" --a", 50_000],
    ["--a-", 50_000],
    [" --token ", 30_000],
    ["key ", 50_000],
    [" 0123456789abcdef", 20_000],
    ["token:        ", 20_000],
    ['\\"', 50_000],
    ['\\"x\\":\\"', 20_000],
    [["-----BE", "GIN PRI", "VATE KEY-----\n"].join(""), 10_000],
    [["-----BE", "GIN PRI", "VATE KEY----- a "].join(""), 10_000],
    [["ya", "29.a."].join(""), 20_000],
    [[" ey", "Jaaaaa.."].join(""), 20_000],
    [" basic ", 20_000],
    ["https://a:b ", 20_000],
    ["token=a..", 20_000],
    ["a".repeat(64) + "=1 ", 5_000],
    [["otp", "auth://"].join(""), 20_000],
    [["otp", "auth://a "].join(""), 20_000],
    [["otp", "auth:\\/\\/a\\"].join(""), 20_000],
    [["otp", "auth%3A%2F%2F"].join(""), 20_000],
    ["%22otpauth", 20_000],
    [["otp", "auth://)))"].join(""), 20_000],
    [["otp", "auth://"].join("") + ").,".repeat(50_000), 1],
    ["\\n%0A\\u003e", 30_000],
    [["op", "s_ey", "J"].join(""), 20_000],
    [["A", "3-ABCDEF-GHJKLM-"].join(""), 20_000],
  ] as const)("stays fast on %j repeated %i times", (unit, times) => {
    const input = unit.repeat(times);
    const started = performance.now();
    redactText(input);
    redactDiagnosticText(input);
    expect(performance.now() - started).toBeLessThan(1_000);
  });
  it("stays linear-time on pathological unclosed json-secret-pair escapes", () => {
    const inputs = [
      '"' + '\\"'.repeat(50_000),
      '"token":"' + '\\"'.repeat(50_000),
      '"token":"' + '\\"x\\":\\"'.repeat(20_000),
    ];
    for (const input of inputs) {
      const started = performance.now();
      redactText(input);
      expect(performance.now() - started).toBeLessThan(500);
    }
  });
  it("stays linear-time (<10ms) on unclosed PEM keys with >=64 repeated Comment headers", () => {
    const header = ["-----BE", "GIN PRI", "VATE KEY-----"].join("");
    const body = "MIIEpAIBAAKCAQEA0Z3VS5JJcds3xfn/ygWyF8PbnGy0AHB7Mhg==";
    const cases: readonly [string, string][] = [
      [header + "\nComment: a a".repeat(64) + "\n!", "[REDACTED]\n!"],
      [header + "\nComment:   ".repeat(64) + "\n!", "[REDACTED]\n!"],
      [header + "\\nComment: a a".repeat(64) + "\\n!", "[REDACTED]\\n!"],
      [header + "\nComment: a a".repeat(64) + "\n" + body + "\nNextLine", "[REDACTED]\nNextLine"],
    ];
    for (let i = 0; i < 2; i++) redactText(header + "\nComment: a a".repeat(8) + "\n!");
    for (const [input, expected] of cases) {
      // discipline-allow: test-wall-clock ReDoS regression latency ceiling (<10ms) for unclosed PEM with >=64 Comment headers
      const started = performance.now();
      const out = redactText(input);
      // discipline-allow: test-wall-clock ReDoS regression latency ceiling (<10ms) for unclosed PEM with >=64 Comment headers
      expect(performance.now() - started).toBeLessThan(10);
      expect(out).toBe(expected);
    }
  });
  it.each(diagnosticTextFixtures)("diagnostic text %#", ({ input, output }) => {
    expect(redactDiagnosticText(input)).toBe(output);
    expect(redactDiagnosticText(output)).toBe(output);
  });
  it("is idempotent on its own output", () => {
    for (const { output } of textFixtures) expect(redactText(output)).toBe(output);
  });
});

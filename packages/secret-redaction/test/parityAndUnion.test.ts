import { describe, expect, it } from "vitest";
import { redactDiagnosticText, redactText } from "../src/index.ts";

describe("single-snapshot union merge, PEM segmentation, url-userinfo, assignment, and 200k stress", () => {
  it("redacts url-userinfo and composite prefixed credentials without prefix leaks", () => {
    const sk = ["sk", "-proj-ABCDEFGHIJKLMNOP1234"].join("");
    const ghp = ["gh", "p_ABCDEFGHIJKLMNOPQRSTUVWXYZ012345"].join("");
    expect(redactText(`https://alice:pre-${sk}@example.com/api`)).toBe(
      "https://alice:[REDACTED]@example.com/api",
    );
    expect(redactText(`token=abc-${sk}. Done.`)).toBe("token=[REDACTED]. Done.");
    expect(redactText(`Bearer pre-${ghp} end`)).toBe("Bearer [REDACTED] end");
    expect(redactText("token=pre-4111 1111 1111 1111 tail")).toBe("token=[REDACTED] tail");
  });

  it("redacts overlapping PEM blocks and adjacent inline tokens without leaking PEM body", () => {
    const pem = [
      "-----BE",
      "GIN PRI",
      "VATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC\n-----EN",
      "D PRI",
      "VATE KEY-----",
    ].join("");
    const sk = ["sk", "-proj-ABCDEFGHIJKLMNOP1234"].join("");
    expect(redactText(`Authorization: ${pem}\nok`)).toBe("Authorization: [REDACTED]\nok");
    expect(redactText(`token=${pem}`)).toBe("token=[REDACTED]");
    expect(redactText(`${pem}${sk}`)).toBe("[REDACTED][REDACTED]");
    expect(redactText(`${pem}token=afterpem123`)).toBe("[REDACTED]token=[REDACTED]");
    expect(redactDiagnosticText(`Authorization: ${pem}\nnext`)).toBe(
      "Authorization: [REDACTED]\nnext",
    );
  });

  it("handles 200,000 matches in linear time without quadratic blowup", () => {
    const count = 200_000;
    const unit = "token=secret123 ";
    const input = unit.repeat(count);
    const expected = "token=[REDACTED] ".repeat(count);
    const started = performance.now();
    const output = redactText(input);
    const elapsedMs = performance.now() - started;
    expect(output === expected).toBe(true);
    expect(elapsedMs).toBeLessThan(4_000);
  });

  it("stays linear on repeated PEM headers followed by mid-line Authorization text", () => {
    const unit = ["-----BE", "GIN PRI", "VATE KEY-----Authorization: x"].join("");
    const count = 12_000;
    const input = unit.repeat(count);
    const expected = "[REDACTED]Authorization: x".repeat(count);
    const started = performance.now();
    const output = redactText(input);
    const elapsedMs = performance.now() - started;
    expect(output === expected).toBe(true);
    expect(elapsedMs).toBeLessThan(1_000);
  });
});

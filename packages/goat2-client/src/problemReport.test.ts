import { describe, expect, it } from "vitest";
import { buildOfflineProblemReport } from "./problemReport.ts";

describe("problemReport client helpers", () => {
  it("offline fallback never attaches host diagnostics or raw transcript", () => {
    const bundle = buildOfflineProblemReport(
      {
        category: "confusing",
        summary: "How do I connect Windows?",
        threadId: "thr_private",
        includeDiagnostics: true,
        includeThreadOutline: true,
        includeRedactedTranscript: true,
      },
      { build: "abc1234", locale: "ko" },
    );

    expect(bundle.offlineFallback).toBe(true);
    expect(bundle.diagnostics).toBeUndefined();
    expect(bundle.threadOutline).toBeUndefined();
    expect(bundle.transcript).toBeUndefined();
    expect(bundle.markdownSummary).not.toContain("thr_private");
    expect(bundle.markdownSummary).toContain("Offline or demo mode");
  });

  it("offline fallback leaves out the devices, addresses, people and secrets a person typed", () => {
    const bundle = buildOfflineProblemReport({
      category: "broken",
      summary: "userId: alice on 192.168.1.24 lost 00008140-001A2B3C4D5E001E, Bearer abcdefgh12345678",
      includeDiagnostics: false,
      includeThreadOutline: false,
      includeRedactedTranscript: false,
    });
    expect(bundle.summary).toBe("userId: [PERSON_1] on [IP_1] lost [DEVICE_1], Bearer [REDACTED]");
    expect(bundle.markdownSummary).toContain(bundle.summary);
    for (const value of ["alice", "192.168", "001A2B3C", "abcdefgh"]) {
      expect(JSON.stringify(bundle)).not.toContain(value);
    }
    expect(bundle.redactionSummary).toMatchObject({ totalRedactions: 4, secrets: 1, privateContext: 3 });
  });

  it("offline fallback leaves out the emails, home folders and link parameters a person typed", () => {
    const bundle = buildOfflineProblemReport({
      category: "broken",
      summary: "alice@example.com /Users/alice/project https://example.com/?state=private",
      includeDiagnostics: false,
      includeThreadOutline: false,
      includeRedactedTranscript: false,
    });
    expect(bundle.summary).toBe("[REDACTED_EMAIL] [REDACTED_PATH]/project https://example.com/?[REDACTED_QUERY]");
    expect(bundle.markdownSummary).toContain(bundle.summary);
    for (const value of ["alice", "state"]) expect(JSON.stringify(bundle)).not.toContain(value);
    expect(bundle.redactionSummary).toEqual({
      totalRedactions: 3,
      secrets: 0,
      paths: 1,
      emails: 1,
      urls: 1,
      privateContext: 0,
    });
  });
});

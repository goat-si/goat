import { describe, expect, it } from "vitest";
import {
  buildOfflineProblemReport,
  fetchBundledHelpDocs,
  fetchProblemReport,
  type HttpRequestInit,
  type ProblemReportBundle,
} from "./problemReport.ts";

describe("problemReport client helpers", () => {
  it("posts strict JSON payload with Bearer authorization to /diagnostics/problem-report", async () => {
    let seenUrl = "";
    let seenInit: HttpRequestInit | undefined;
    const fakeBundle: ProblemReportBundle = {
      schemaVersion: 1,
      reportId: "GOAT-1234ABCD",
      createdAt: "2026-12-09T00:00:00Z",
      category: "broken",
      summary: "Bot stopped without running tools",
      redactionSummary: {
        totalRedactions: 2,
        secrets: 1,
        paths: 1,
        emails: 0,
        urls: 0,
        privateContext: 0,
      },
      markdownSummary: "# GOAT Problem Report (GOAT-1234ABCD)",
    };

    const result = await fetchProblemReport(
      "http://127.0.0.1:4321/",
      "ui-secret-token",
      {
        category: "broken",
        summary: "Bot stopped without running tools",
        threadId: "thr_abc",
        includeDiagnostics: true,
        includeThreadOutline: true,
        includeRedactedTranscript: false,
      },
      async (url, init) => {
        seenUrl = url;
        seenInit = init;
        return {
          ok: true,
          status: 200,
          json: async () => fakeBundle,
        };
      },
    );

    expect(result.ok).toBe(true);
    expect(seenUrl).toBe("http://127.0.0.1:4321/diagnostics/problem-report");
    expect(seenInit?.headers?.Authorization).toBe("Bearer ui-secret-token");
    expect(JSON.parse(String(seenInit?.body))).toEqual({
      category: "broken",
      summary: "Bot stopped without running tools",
      threadId: "thr_abc",
      includeDiagnostics: true,
      includeThreadOutline: true,
      includeRedactedTranscript: false,
    });
  });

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

  it("fetches bundled user guides from GET /help/docs", async () => {
    const docs = await fetchBundledHelpDocs(
      "http://127.0.0.1:4321",
      "ui-token",
      async (url, init) => {
        expect(url).toBe("http://127.0.0.1:4321/help/docs");
        expect(init?.headers?.Authorization).toBe("Bearer ui-token");
        return {
          ok: true,
          status: 200,
          json: async () => ({
            docs: [
              {
                path: "bundled/connecting-computers.md",
                title: "Connecting Computers",
                content: "# Connecting Computers",
              },
            ],
          }),
        };
      },
    );
    expect(docs).toHaveLength(1);
    expect(docs?.[0]?.path).toBe("bundled/connecting-computers.md");
  });
});

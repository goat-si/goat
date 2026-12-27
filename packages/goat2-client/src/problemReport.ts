// Platform-neutral client helpers for in-app Problem Reports (`POST /diagnostics/problem-report`)
// and bundled user guides (`GET /help/docs`).
//
// When connected to a live GOAT host, bundles (diagnostics, thread outline, optional redacted
// transcript) are assembled and double-scrubbed strictly on the host. When offline or running
// without a live HTTP host, the offline fallback emits ONLY user-authored category/summary plus
// non-sensitive client metadata and NEVER attaches raw local thread transcripts.

import { scrubIdentifiers } from "./shared/identifiers.ts";
import { redactSecretText } from "./shared/secretText.ts";

export type ProblemReportCategory =
  | "broken"
  | "confusing"
  | "missing_feature"
  | "wrong_docs"
  | "other";

export interface ProblemReportRequest {
  readonly category: ProblemReportCategory;
  readonly summary: string;
  readonly threadId?: string | null | undefined;
  readonly includeDiagnostics: boolean;
  readonly includeThreadOutline: boolean;
  readonly includeRedactedTranscript: boolean;
}

export interface RedactionSummary {
  readonly totalRedactions: number;
  readonly secrets: number;
  readonly paths: number;
  readonly emails: number;
  readonly urls: number;
  readonly privateContext: number;
}

export interface ToolOutcomeSummary {
  readonly tool: string;
  readonly succeeded: number;
  readonly failed: number;
}

export interface ThreadOutline {
  readonly threadKind: string;
  readonly turnCount: number;
  readonly userMessageCount: number;
  readonly assistantMessageCount: number;
  readonly toolOutcomes: ReadonlyArray<ToolOutcomeSummary>;
  readonly recentStopReasons: ReadonlyArray<string>;
}

export interface RedactedTranscriptTurn {
  readonly role: string;
  readonly seq: number;
  readonly text: string;
  readonly truncated: boolean;
}

export interface RedactedTranscript {
  readonly turns: ReadonlyArray<RedactedTranscriptTurn>;
  readonly omittedOlderTurns: number;
  readonly truncated: boolean;
  readonly totalBytes: number;
}

export interface ProblemReportBundle {
  readonly schemaVersion: number;
  readonly reportId: string;
  readonly createdAt: string;
  readonly category: ProblemReportCategory;
  readonly summary: string;
  readonly redactionSummary: RedactionSummary;
  readonly diagnostics?: unknown;
  readonly threadOutline?: ThreadOutline;
  readonly transcript?: RedactedTranscript;
  readonly markdownSummary: string;
  /** True only when generated client-side because no live HTTP host was reachable. */
  readonly offlineFallback?: boolean;
}

export interface BundledHelpDoc {
  readonly path: string;
  readonly title: string;
  readonly content: string;
}

export interface HttpRequestInit {
  readonly method?: string;
  readonly headers?: Readonly<Record<string, string>>;
  readonly body?: string;
}

export interface HttpResponseLike {
  readonly ok: boolean;
  readonly status: number;
  json(): Promise<unknown>;
}

export type FetchLike = (input: string, init?: HttpRequestInit) => Promise<HttpResponseLike>;

const CATEGORY_LABELS: Record<ProblemReportCategory, string> = {
  broken: "Something broke",
  confusing: "Confusing",
  missing_feature: "Missing feature",
  wrong_docs: "Wrong docs",
  other: "Other",
};

function stripTrailingSlash(baseUrl: string): string {
  return baseUrl.endsWith("/") ? baseUrl.slice(0, -1) : baseUrl;
}

/** Calls `POST /diagnostics/problem-report` on the authenticated local host. */
export async function fetchProblemReport(
  baseUrl: string,
  token: string,
  request: ProblemReportRequest,
  fetchImpl: FetchLike,
): Promise<{ readonly ok: true; readonly bundle: ProblemReportBundle } | { readonly ok: false; readonly error: string }> {
  const payload: Record<string, unknown> = {
    category: request.category,
    summary: request.summary,
    includeDiagnostics: request.includeDiagnostics,
    includeThreadOutline: request.includeThreadOutline,
    includeRedactedTranscript: request.includeRedactedTranscript,
  };
  if (request.threadId && request.threadId.trim().length > 0) {
    payload.threadId = request.threadId.trim();
  }
  try {
    const res = await fetchImpl(`${stripTrailingSlash(baseUrl)}/diagnostics/problem-report`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify(payload),
    });
    if (!res.ok) {
      let detail = `HTTP ${res.status}`;
      try {
        const body = (await res.json()) as { error?: unknown };
        if (typeof body.error === "string" && body.error.trim().length > 0) {
          detail = body.error;
        }
      } catch {
        // Ignore non-JSON error body.
      }
      return { ok: false, error: detail };
    }
    const bundle = (await res.json()) as ProblemReportBundle;
    if (!bundle || typeof bundle.reportId !== "string" || typeof bundle.markdownSummary !== "string") {
      return { ok: false, error: "Invalid problem report response from host." };
    }
    return { ok: true, bundle };
  } catch (err) {
    return {
      ok: false,
      error: err instanceof Error ? err.message : "Failed to reach host.",
    };
  }
}

/**
 * Offline / demo client-only fallback bundle.
 * Never attaches a real conversation transcript or fabricated host diagnostics because full
 * private-literal scrubbing only runs on the host.
 */
export function buildOfflineProblemReport(
  request: ProblemReportRequest,
  clientInfo: { readonly build?: string | null; readonly locale?: string } = {},
): ProblemReportBundle {
  const suffix = Math.random().toString(16).slice(2, 10).toUpperCase().padEnd(8, "0");
  const reportId = `GOAT-LOCAL-${suffix}`;
  const createdAt = new Date().toISOString();
  // No host reads this one, so what the person typed is cleaned here.
  const secretFree = redactSecretText(request.summary.trim());
  const { text: summary, replaced } = scrubIdentifiers(secretFree);
  const secrets = secretFree.split("[REDACTED]").length - 1;
  const lines = [
    `# GOAT Problem Report (${reportId})`,
    "",
    `- **Created:** ${createdAt}`,
    `- **Category:** ${CATEGORY_LABELS[request.category]}`,
    ...(clientInfo.build ? [`- **Client build:** \`${clientInfo.build}\``] : []),
    ...(clientInfo.locale ? [`- **Locale:** \`${clientInfo.locale}\``] : []),
    "- **Host status:** Offline or demo mode (host diagnostics and server-redacted thread transcript were not attached).",
    "",
    "## Summary",
    "",
    summary.length > 0 ? summary : "_(no summary provided)_",
    "",
  ];
  return {
    schemaVersion: 1,
    reportId,
    createdAt,
    category: request.category,
    summary,
    redactionSummary: {
      totalRedactions: secrets + replaced,
      secrets,
      paths: 0,
      emails: 0,
      urls: 0,
      privateContext: replaced,
    },
    markdownSummary: lines.join("\n"),
    offlineFallback: true,
  };
}

/** Calls `GET /help/docs` on the authenticated local host to retrieve bundled user guides. */
export async function fetchBundledHelpDocs(
  baseUrl: string,
  token: string,
  fetchImpl: FetchLike,
): Promise<ReadonlyArray<BundledHelpDoc> | null> {
  try {
    const res = await fetchImpl(`${stripTrailingSlash(baseUrl)}/help/docs`, {
      method: "GET",
      headers: {
        Authorization: `Bearer ${token}`,
      },
    });
    if (!res.ok) return null;
    const data = (await res.json()) as { docs?: unknown };
    if (!data || !Array.isArray(data.docs)) return null;
    return data.docs.filter(
      (entry): entry is BundledHelpDoc =>
        typeof entry === "object" &&
        entry !== null &&
        typeof (entry as BundledHelpDoc).path === "string" &&
        typeof (entry as BundledHelpDoc).title === "string" &&
        typeof (entry as BundledHelpDoc).content === "string",
    );
  } catch {
    return null;
  }
}

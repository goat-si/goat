import { expect, it, vi } from "vitest";
import { beginIssueCreate, captureUnknownIssueCreate, clearRefreshedIssueCreate, finishIssueCreate, issueCreateState } from "./issueCreateGuard.ts";

it("scopes uncertain creates to a repository and ignores refreshes started while pending", () => {
  const a = { host: "github.com", repository: "guard/a" };
  const b = { host: "github.com", repository: "guard/b" };
  const attempt = beginIssueCreate(a, "Bug", "viewer");
  expect(attempt).not.toBeNull();
  if (!attempt) return;
  expect(beginIssueCreate({ host: "GITHUB.COM", repository: "GUARD/A" }, "Bug", "viewer")).toBeNull();
  expect(issueCreateState(b)).toBeNull();
  const beforeResult = captureUnknownIssueCreate(a);
  finishIssueCreate(a, attempt, true);
  clearRefreshedIssueCreate(a, beforeResult);
  expect(issueCreateState(a)).toBe("unknown");
  const afterResult = captureUnknownIssueCreate(a);
  clearRefreshedIssueCreate(b, afterResult);
  expect(issueCreateState(a)).toBe("unknown");
  clearRefreshedIssueCreate(a, afterResult);
  expect(issueCreateState(a)).toBeNull();
});

it("retains an unknown outcome when the web app is reloaded", async () => {
  const values = new Map<string, string>();
  vi.stubGlobal("localStorage", { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value), removeItem: (key: string) => values.delete(key) });
  try {
    vi.resetModules();
    const first = await import("./issueCreateGuard.ts");
    const repo = { host: "github.com", repository: "guard/reload" };
    const attempt = first.beginIssueCreate(repo, "Bug", "viewer");
    expect(attempt).not.toBeNull();
    if (!attempt) return;
    vi.resetModules();
    const duringRequest = await import("./issueCreateGuard.ts");
    expect(duringRequest.issueCreateState(repo)).toBe("unknown");
    expect(duringRequest.beginIssueCreate(repo, "Bug", "viewer")).toBeNull();
    first.finishIssueCreate(repo, attempt, true);
    vi.resetModules();
    const reloaded = await import("./issueCreateGuard.ts");
    expect(reloaded.issueCreateState(repo)).toBe("unknown");
    expect(reloaded.captureUnknownIssueCreate(repo)).toMatchObject({ title: "Bug", accountId: "viewer", startedAt: attempt.startedAt });
    expect(reloaded.beginIssueCreate(repo, "Bug", "viewer")).toBeNull();
    reloaded.clearRefreshedIssueCreate(repo, reloaded.captureUnknownIssueCreate(repo));
    expect(reloaded.issueCreateState(repo)).toBeNull();
  } finally { vi.unstubAllGlobals(); vi.resetModules(); }
});

it("refuses a create when durable guard storage is unavailable", () => {
  vi.stubGlobal("localStorage", { getItem: () => { throw new Error("unavailable"); } });
  try {
    const repo = { host: "github.com", repository: "guard/unavailable" };
    expect(issueCreateState(repo)).toBe("unknown");
    expect(beginIssueCreate(repo, "Bug", "viewer")).toBeNull();
  } finally { vi.unstubAllGlobals(); }
});

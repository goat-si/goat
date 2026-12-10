// The phone runtime's small wire narrowers are @goat2/client's, imported, never copied (Part 3 wave 6B): the request
// kind a thread shows, the trimmed optional strings its projection reads, a pull request's state, the wrong-frame copy,
// the memory model default and the record and string readers of computer use history. Behavior is pinned through the runtime's own exports, and the source
// scan keeps a local copy from coming back.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "@effect/vitest";
import { MEMORY_DEFAULT_SEMANTIC_MODEL_ID, normalizePullRequestState } from "@goat2/client";
import type { MemoryStatusSnapshot, PullRequestSummary } from "@goat2/contracts-rs";
import { decodeGoat2MemoryStatus } from "@goat2/client/memory";
import { toV1WriteSummary } from "./prMethods.writes.ts";

const source = (file: string) => readFileSync(new URL(`./${file}`, import.meta.url), "utf8");

const summary = (state: string): PullRequestSummary =>
  ({
    host: "github.com", repository: "goat-si/goat", number: 7, title: "t", url: "https://github.com/goat-si/goat/pull/7",
    state, isDraft: false, headBranch: "h", baseBranch: "goat2", syncedAt: "2026-12-09T00:00:00.000Z",
  }) as unknown as PullRequestSummary;

describe("phone runtime = @goat2/client narrowers", () => {
  it("narrows a pull request state exactly like normalizePullRequestState", () => {
    const ref = { projectId: "p", cwd: "/w", number: 7 } as unknown as Parameters<typeof toV1WriteSummary>[0];
    for (const state of ["open", "closed", "merged", "draft", "locked", ""]) {
      expect(toV1WriteSummary(ref, summary(state)).state).toBe(normalizePullRequestState(state));
    }
  });

  it("defaults a missing semantic block to the shared memory model id", () => {
    const status = decodeGoat2MemoryStatus({} as MemoryStatusSnapshot);
    expect(status.semantic?.modelId).toBe(MEMORY_DEFAULT_SEMANTIC_MODEL_ID);
  });

  it("keeps no local copy of a narrower @goat2/client exports", () => {
    const copies: ReadonlyArray<readonly [string, RegExp]> = [
      ["threadProjection.ts", /const (clampReqKind|REQUEST_KINDS|optStr)\b/],
      ["threadProjectionItems.ts", /const (clampReqKind|REQUEST_KINDS|optStr)\b/],
      ["threadProjectionDetails.ts", /const optStr\b/],
      ["threadProjectionSubagents.ts", /const optStr\b/],
      ["gitMethods.ts", /function mapPullRequestState\b/],
      ["prMethods.writes.ts", /summary\.state === "closed"/],
      ["prMethods.ts", /"The host answered with the wrong frame\."/],
      ["memoryMethods.ts", /"hotchpotch\/bekko-embedding-v1-a8m"/],
      ["computerUseHistoryMethod.ts", /function (asRecord|nonEmptyString)\b|trimmed\.length > 0/],
      // Part 3 Wave 7: the wire reads host_status through readHostStatusFlags.
      ["wire.ts", /let (remoteCaps|softDeleteReceipts|vcsLiveStatusSupported|threadPrTrackingSupported|botModelPolicySupported|slackChannelSupported|fleetUsageSupported)\b|frame\.pullRequestMethods/],
    ];
    const found = copies.filter(([file, pattern]) => pattern.test(source(file))).map(([file]) => file);
    expect(found).toEqual([]);
  });
});

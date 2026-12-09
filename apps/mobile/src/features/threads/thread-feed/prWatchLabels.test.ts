import { parsePrWatchWake } from "@goat2/client";
import { describe, expect, it } from "vite-plus/test";
import { fallbackTranslate } from "../../../i18n/safeGT";
import { prWatchSummaryLabel } from "./prWatchLabels";

// The exact texts goat2-host-core core/pr_watch.rs and core/pr_watch/batch.rs send.
const url = (n: number) => `https://github.com/goat-si/goat/pull/${n}`;
const merged = (n: number) => `Pull request #${n} (${url(n)}) was merged, so GOAT stopped watching it.`;
const update = (n: number, lines: string[]) =>
  `Update on pull request #${n} (${url(n)}), which GOAT is watching for you:\n${lines.join("\n")}`;
const batch = (parts: string[]) =>
  `Updates on ${parts.length} pull requests GOAT is watching for you, oldest first:\n\n${parts.join("\n\n")}`;
const summary = (text: string) => prWatchSummaryLabel(parsePrWatchWake(text)!, fallbackTranslate);

describe("prWatchSummaryLabel", () => {
  it("names one pull request's status", () => {
    expect(summary(merged(4833))).toBe("PR #4833 · Merged");
    expect(summary(update(4856, ["- All 25 checks passed."]))).toBe("PR #4856 · All 25 checks passed");
    expect(summary(update(1, ["- All 1 check passed."]))).toBe("PR #1 · 1 check passed");
    expect(summary(update(7, ["- Checks failed on abcdef1:", "  - a (required)", "  - b (advisory)"]))).toBe(
      "PR #7 · 2 checks failed",
    );
    expect(summary(update(9, ["- The branch now conflicts with goat2.", "- 1 new comment:", "  - bob: hi"]))).toBe(
      "PR #9 · Conflicts with goat2, 1 new comment",
    );
  });

  it("keeps required checks, minutes without checks and a stop after read failures", () => {
    expect(summary(update(2, ["- All 3 required checks passed."]))).toBe("PR #2 · All 3 required checks passed");
    expect(
      summary(update(2, ["- No checks have reported after 15 minutes. None may be configured to run on this change."])),
    ).toBe("PR #2 · No checks have reported after 15 minutes");
    expect(
      summary(
        `GOAT stopped watching pull request #3 (${url(3)}) because it failed to read it from the host 8 times in a row. Check it yourself, and call goat_pull_request_watch only if it is still open.`,
      ),
    ).toBe("PR #3 · GOAT stopped watching");
  });

  it("groups a batch by status", () => {
    expect(summary(batch([4833, 4844, 4849, 4854].map(merged)))).toBe(
      "4 PR updates · Merged #4833, #4844, #4849, #4854",
    );
    expect(summary(batch([...[1, 2, 3, 4, 5].map(merged), update(4856, ["- All 3 checks passed."])]))).toBe(
      "6 PR updates · Merged (5), Checks passed #4856",
    );
  });
});

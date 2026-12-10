import { expect, it } from "vitest";
import type { LogLine } from "@goat2/contracts-rs";
import { deriveStatusBanners } from "./StatusBanners.tsx";

it("suppresses the run rate-limit banner when composer recovery is shown", () => {
  const lines = [{ v: 1, seq: 1, at: "2026-12-01T00:00:00Z", type: "run.finished", runId: "r", outcome: "failed", reason: "429 Too Many Requests" }] as LogLine[];
  const base = { connection: "open" as const, lines, cardStatus: "failed" as const };
  expect(deriveStatusBanners(base).some((banner) => banner.id === "rate-limit-run")).toBe(true);
  expect(deriveStatusBanners({ ...base, usageLimitRecovery: true }).some((banner) => banner.id === "rate-limit-run")).toBe(false);
});

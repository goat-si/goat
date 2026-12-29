import { expect, it } from "vitest";
import type { LogLine, ProviderWireUsage } from "@goat2/contracts-rs";
import { selectUsage } from "../agents/usageSelection.ts";
import { deriveStatusBanners } from "./StatusBanners.tsx";

it("suppresses the run rate-limit banner when composer recovery is shown", () => {
  const lines = [{ v: 1, seq: 1, at: "2026-12-01T00:00:00Z", type: "run.finished", runId: "r", outcome: "failed", reason: "429 Too Many Requests" }] as LogLine[];
  const base = { connection: "open" as const, lines, cardStatus: "failed" as const };
  expect(deriveStatusBanners(base).some((banner) => banner.id === "rate-limit-run")).toBe(true);
  expect(deriveStatusBanners({ ...base, usageLimitRecovery: true }).some((banner) => banner.id === "rate-limit-run")).toBe(false);
});

it("suppresses proactive Usage limit reached banner for Aside Free Weekly while preserving real failed-run rate limits", () => {
  const asideWire: ProviderWireUsage = {
    providerInstanceId: "aside",
    checkedAt: "2026-12-29T00:00:00Z",
    windows: [{
      id: "weekly",
      kind: "weekly",
      label: "Free · Weekly",
      usedPercent: 100,
      exhausted: true,
      resetsAt: "2027-01-01T00:00:00.000Z",
    }],
  };
  const asideSelection = selectUsage(asideWire, "anthropic/claude-opus-5-6", Date.parse("2026-12-29T10:00:00Z"), "aside");
  expect(
    deriveStatusBanners({ connection: "open", providerUsage: asideSelection }).some((banner) => banner.id === "rate-limit-usage"),
  ).toBe(false);

  // Real runtime turn failure on Aside still surfaces the run rate-limit banner when no recovery card is open.
  const failedLines = [{ v: 1, seq: 1, at: "2026-12-29T10:00:00Z", type: "run.finished", runId: "r1", outcome: "failed", reason: "429 Too Many Requests" }] as LogLine[];
  expect(
    deriveStatusBanners({ connection: "open", providerUsage: asideSelection, lines: failedLines, cardStatus: "failed" }).some((banner) => banner.id === "rate-limit-run"),
  ).toBe(true);

  // Non-Aside provider with the same exhausted weekly window still surfaces Usage limit reached.
  const codexSelection = selectUsage({ ...asideWire, providerInstanceId: "codex" }, "gpt-6-luna", Date.parse("2026-12-29T10:00:00Z"), "codex");
  expect(
    deriveStatusBanners({ connection: "open", providerUsage: codexSelection }).some((banner) => banner.id === "rate-limit-usage"),
  ).toBe(true);
});

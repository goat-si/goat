import { describe, expect, it } from "vitest";
import { quotaWindowsForModel, shownQuotaWindows, summaryQuotaWindows } from "./antigravityQuota.ts";

const w = (id: string, kind = id.endsWith("5h") ? "session" : "weekly", label = id) => ({ id, kind, label });
const FOUR = [w("gemini-weekly"), w("gemini-5h"), w("3p-weekly"), w("3p-5h")];
const ids = (windows: ReadonlyArray<{ readonly id: string }>) => windows.map((window) => window.id);

describe("Antigravity quota windows", () => {
  it("shows Gemini only, by id or label, and leaves other drivers alone", () => {
    expect(ids(shownQuotaWindows("antigravity", FOUR))).toEqual(["gemini-weekly", "gemini-5h"]);
    expect(ids(shownQuotaWindows("antigravity", [w("w1", "weekly", "Gemini Models · Weekly"), w("w2", "weekly", "Claude Models · Weekly")]))).toEqual(["w1"]);
    expect(shownQuotaWindows("codex", FOUR)).toBe(FOUR);
    expect(shownQuotaWindows(undefined, FOUR)).toBe(FOUR);
  });

  it("sums up with every Gemini week, else with Gemini, else with nothing", () => {
    expect(ids(summaryQuotaWindows("antigravity", FOUR))).toEqual(["gemini-weekly"]);
    expect(ids(summaryQuotaWindows("antigravity", [...FOUR, w("gemini-carbon-weekly")]))).toEqual(["gemini-weekly", "gemini-carbon-weekly"]);
    expect(ids(summaryQuotaWindows("antigravity", FOUR.slice(1)))).toEqual(["gemini-5h"]);
    expect(summaryQuotaWindows("antigravity", FOUR.slice(2))).toEqual([]);
    expect(summaryQuotaWindows("codex", FOUR)).toBe(FOUR);
  });

  it("finds the windows that can stop a model", () => {
    const forModel = (model: string | null, windows = FOUR) => ids(quotaWindowsForModel("antigravity", windows, model));
    expect(forModel("gemini-4-neon")).toEqual(["gemini-weekly", "gemini-5h"]);
    expect(forModel("ag/claude-opus-5-5")).toEqual(["3p-weekly", "3p-5h"]);
    expect(forModel("claude-opus-5-5", FOUR.slice(0, 2))).toEqual([]);
    expect(forModel("antigravity-default")).toEqual(ids(FOUR));
    expect(forModel("gemini-4-carbon")).toEqual(["gemini-weekly", "gemini-5h"]);
    expect(forModel("gemini-4-carbon", [...FOUR, w("gemini-carbon-weekly")])).toEqual(["gemini-carbon-weekly"]);
    expect(quotaWindowsForModel("codex", FOUR, "gpt-6.1-sol")).toBe(FOUR);
    expect(forModel("gemini-4-neon", [...FOUR, w("gemini-argon-weekly")])).toEqual(["gemini-weekly", "gemini-5h"]);
    expect(forModel(null)).toEqual(ids(FOUR));
  });

  it("suppresses Aside built-in subscription quota windows across all helpers", () => {
    const ASIDE_WEEKLY = [w("weekly", "weekly", "Free · Weekly")];
    for (const driver of ["aside", "Aside", " aside ", "aside_acp", "aside-acp", "aside-2", "aside_2", "aside:2"]) {
      expect(shownQuotaWindows(driver, ASIDE_WEEKLY)).toEqual([]);
      expect(summaryQuotaWindows(driver, ASIDE_WEEKLY)).toEqual([]);
      expect(quotaWindowsForModel(driver, ASIDE_WEEKLY, "anthropic/claude-opus-5-6")).toEqual([]);
      expect(quotaWindowsForModel(driver, ASIDE_WEEKLY, "aside/normal")).toEqual([]);
      expect(quotaWindowsForModel(driver, ASIDE_WEEKLY, null)).toEqual([]);
    }
    expect(shownQuotaWindows("claudeAgent", ASIDE_WEEKLY)).toBe(ASIDE_WEEKLY);
    expect(summaryQuotaWindows("claudeAgent", ASIDE_WEEKLY)).toBe(ASIDE_WEEKLY);
    expect(quotaWindowsForModel("claudeAgent", ASIDE_WEEKLY, "claude-opus-5-6")).toBe(ASIDE_WEEKLY);
  });
});

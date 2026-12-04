import { expect, it } from "vite-plus/test";
import { beginGitTextGeneration, clearGitTextGeneration, gitTextGenerationEnabled, setGitTextGeneration } from "./gitTextGeneration.ts";

it("ignores stale connection events and resets readiness on disconnect", () => {
  const old = {};
  const current = {};
  beginGitTextGeneration("env", old);
  setGitTextGeneration("env", old, true);
  expect(gitTextGenerationEnabled("env")).toBe(true);
  beginGitTextGeneration("env", current);
  expect(gitTextGenerationEnabled("env")).toBe(false);
  setGitTextGeneration("env", old, true);
  clearGitTextGeneration("env", old);
  expect(gitTextGenerationEnabled("env")).toBe(false);
  setGitTextGeneration("env", current, true);
  expect(gitTextGenerationEnabled("env")).toBe(true);
  clearGitTextGeneration("env", current);
  expect(gitTextGenerationEnabled("env")).toBe(false);
});

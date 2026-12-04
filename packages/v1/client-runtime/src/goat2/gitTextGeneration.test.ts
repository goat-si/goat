import { expect, it } from "vite-plus/test";
import { beginGitTextGeneration, clearGitTextGeneration, gitTextGenerationEnabled, gitTextGenerationStatus, setGitTextGeneration } from "./gitTextGeneration.ts";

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

// Review R1 P2 (wiring): a GOAT 2 environment whose session ended or whose host_status
// subscription failed reads as known-not-ready (false), never unknown (null): unknown would let
// the phone fall back to the GOAT 1 config route and offer a blank commit message.
it("keeps a disconnected GOAT 2 environment known and not ready", () => {
  const owner = {};
  expect(gitTextGenerationStatus("env-disconnect")).toBeNull();
  beginGitTextGeneration("env-disconnect", owner);
  setGitTextGeneration("env-disconnect", owner, true);
  expect(gitTextGenerationStatus("env-disconnect")).toBe(true);
  clearGitTextGeneration("env-disconnect", owner);
  expect(gitTextGenerationStatus("env-disconnect")).toBe(false);
  setGitTextGeneration("env-disconnect", owner, true);
  expect(gitTextGenerationStatus("env-disconnect")).toBe(false);
  const next = {};
  beginGitTextGeneration("env-disconnect", next);
  setGitTextGeneration("env-disconnect", next, true);
  expect(gitTextGenerationStatus("env-disconnect")).toBe(true);
});

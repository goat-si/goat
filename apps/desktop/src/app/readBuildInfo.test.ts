import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { describeCheckout, readBuildInfo, UNDESCRIBED_CHECKOUT, versionLabelOf, type GitCommand } from "./readBuildInfo.ts";

const dirs: string[] = [];
const scratch = () => {
  const dir = mkdtempSync(join(tmpdir(), "goat2-build-info-"));
  dirs.push(dir);
  return dir;
};
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** A git that answers like a dirty checkout on a branch, and records each call. */
const fakeGit = (calls: string[][]): GitCommand => async (repoRoot, args) => {
  calls.push([repoRoot, ...args]);
  if (args.includes("--short=12")) return "0123456789ab\n";
  if (args.includes("--abbrev-ref")) return "goat2_lane\n";
  if (args[0] === "status") return " M apps/desktop/src/main.ts\n";
  throw new Error(`unexpected git ${args.join(" ")}`);
};

describe("readBuildInfo (P4-A: no child process before the first window)", () => {
  it("returns build-info.json and never asks git when the package has one", async () => {
    const appPath = scratch();
    const stamped = { commit: "fedcba987654", branch: "goat2", dirty: false, builtAt: "2026-12-09T00:00:00Z", channel: "nightly", hostVersion: "0.1.0" };
    writeFileSync(join(appPath, "build-info.json"), JSON.stringify(stamped));
    const calls: string[][] = [];
    let described = 0;
    assert.deepEqual(readBuildInfo("/repo", appPath, () => described++, fakeGit(calls)), stamped);
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(described, 0);
    assert.deepEqual(calls, []);
  });

  it("answers at once without build-info.json and hands over git's description later", async () => {
    const calls: string[][] = [];
    let resolveDescribed!: (value: unknown) => void;
    const described = new Promise((resolve) => (resolveDescribed = resolve));
    const first = readBuildInfo("/repo", scratch(), resolveDescribed, fakeGit(calls));
    // Synchronous answer: nothing ran yet, so the module that called it is not held back by git.
    assert.deepEqual(first, UNDESCRIBED_CHECKOUT);
    assert.deepEqual(await described, { commit: "0123456789ab", branch: "goat2_lane", dirty: true, builtAt: null });
    assert.deepEqual(
      calls.map((call) => call.join(" ")).sort(),
      ["/repo rev-parse --abbrev-ref HEAD", "/repo rev-parse --short=12 HEAD", "/repo status --porcelain"],
    );
  });
});

describe("describeCheckout", () => {
  it("never rejects: a git that fails reads as an unknown, clean checkout", async () => {
    const failing: GitCommand = async () => {
      throw new Error("git: not found");
    };
    assert.deepEqual(await describeCheckout("/repo", failing), UNDESCRIBED_CHECKOUT);
  });

  it("reads a clean checkout as not dirty", async () => {
    const clean: GitCommand = async (_root, args) => (args[0] === "status" ? "" : args.includes("--short=12") ? "aaaaaaaaaaaa" : "goat2");
    assert.deepEqual(await describeCheckout("/repo", clean), { commit: "aaaaaaaaaaaa", branch: "goat2", dirty: false, builtAt: null });
  });
});

describe("versionLabelOf", () => {
  it("shows branch, commit and +dirty", () => {
    assert.equal(versionLabelOf({ commit: "0123456789ab", branch: "goat2", dirty: true, builtAt: null }), "goat2 0123456789ab+dirty");
    assert.equal(versionLabelOf(UNDESCRIBED_CHECKOUT), "unknown unknown");
  });
});

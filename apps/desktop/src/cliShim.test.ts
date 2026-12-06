import assert from "node:assert/strict";
import { lstatSync, mkdirSync, mkdtempSync, readFileSync, readlinkSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

import { inspectCliShims, parseCliVersionOutput, syncCliShims } from "./cliShim.ts";

function makeTempEnv(): { root: string; localBin: string; bundledBin: string; cleanup: () => void } {
  const root = mkdtempSync(join(tmpdir(), "goat2-clishim-test-"));
  const localBin = join(root, ".local", "bin");
  const bundledBin = join(root, "GOAT 2.app", "Contents", "Resources", "bin");
  mkdirSync(localBin, { recursive: true });
  mkdirSync(bundledBin, { recursive: true });
  for (const name of ["goat2", "goat2-host", "goat2-pen"]) {
    writeFileSync(join(bundledBin, name), `bundled-${name}`, { mode: 0o755 });
  }
  return {
    root,
    localBin,
    bundledBin,
    cleanup: () => rmSync(root, { recursive: true, force: true }),
  };
}

describe("cliShim (C-REPL)", () => {
  it("detects stale regular-file binaries in ~/.local/bin with clear version-mismatch diagnostics and never clobbers them", () => {
    const env = makeTempEnv();
    try {
      const staleHost = join(env.localBin, "goat2-host");
      const staleCli = join(env.localBin, "goat2");
      const currentPen = join(env.localBin, "goat2-pen");
      writeFileSync(staleHost, "old-host-binary", { mode: 0o755 });
      writeFileSync(staleCli, "old-cli-binary", { mode: 0o755 });
      writeFileSync(currentPen, "current-pen-binary", { mode: 0o755 });

      const sync = syncCliShims({
        bundledBinDir: env.bundledBin,
        localBinDir: env.localBin,
        platform: "darwin",
        expectedVersion: "2.4.0",
        readVersion: (_path, name) => (name === "goat2-pen" ? "2.4.0" : "2.1.0"),
      });

      assert.equal(sync.report.hasStaleRegularBinaries, true);
      assert.equal(sync.report.hasVersionMismatch, true);
      assert.equal(sync.report.runningServiceHostGuarded, false);

      const hostResult = sync.results.find((r) => r.name === "goat2-host")!;
      const cliResult = sync.results.find((r) => r.name === "goat2")!;
      const penResult = sync.results.find((r) => r.name === "goat2-pen")!;

      assert.equal(hostResult.entry.status, "stale_regular_file");
      assert.equal(hostResult.action, "skipped_regular_file");
      assert.match(hostResult.entry.diagnostic ?? "", /2\.1\.0 != bundled 2\.4\.0/);
      assert.match(hostResult.entry.diagnostic ?? "", /goat2-host/);

      assert.equal(cliResult.entry.status, "stale_regular_file");
      assert.equal(cliResult.action, "skipped_regular_file");
      assert.match(cliResult.entry.diagnostic ?? "", /2\.1\.0 != bundled 2\.4\.0/);

      assert.equal(penResult.entry.status, "regular_file_current");
      assert.equal(penResult.action, "skipped_regular_file");
      assert.equal(penResult.entry.versionMismatch, false);

      // Regular files on disk must NEVER be overwritten or replaced with symlinks.
      assert.equal(lstatSync(staleHost).isSymbolicLink(), false);
      assert.equal(readFileSync(staleHost, "utf8"), "old-host-binary");
      assert.equal(lstatSync(staleCli).isSymbolicLink(), false);
      assert.equal(readFileSync(staleCli, "utf8"), "old-cli-binary");
      assert.equal(readFileSync(currentPen, "utf8"), "current-pen-binary");
    } finally {
      env.cleanup();
    }
  });

  it("guards a running service host from being clobbered even when ~/.local/bin/goat2-host is a stale symlink", () => {
    const env = makeTempEnv();
    try {
      const oldTarget = join(env.root, "old-version", "goat2-host");
      mkdirSync(join(env.root, "old-version"), { recursive: true });
      writeFileSync(oldTarget, "running-service-host", { mode: 0o755 });
      const shimHost = join(env.localBin, "goat2-host");
      symlinkSync(oldTarget, shimHost);

      const sync = syncCliShims({
        bundledBinDir: env.bundledBin,
        localBinDir: env.localBin,
        platform: "darwin",
        expectedVersion: "2.4.0",
        runningHostExecutable: oldTarget,
      });

      assert.equal(sync.report.runningServiceHostGuarded, true);
      const hostResult = sync.results.find((r) => r.name === "goat2-host")!;
      assert.equal(hostResult.entry.status, "symlink_stale");
      assert.equal(hostResult.entry.guardedByRunningServiceHost, true);
      assert.equal(hostResult.action, "skipped_running_service_host");
      assert.match(hostResult.entry.diagnostic ?? "", /running service\/standalone host guards it/);
      assert.equal(readlinkSync(shimHost), oldTarget);

      // Missing non-host shims (goat2, goat2-pen) can still be safely linked.
      assert.equal(sync.results.find((r) => r.name === "goat2")?.action, "linked");
      assert.equal(sync.results.find((r) => r.name === "goat2-pen")?.action, "linked");
    } finally {
      env.cleanup();
    }
  });

  it("updates stale symlinks and links missing shims atomically when unguarded", () => {
    const env = makeTempEnv();
    try {
      const oldTarget = join(env.root, "old-cli");
      writeFileSync(oldTarget, "old", { mode: 0o755 });
      symlinkSync(oldTarget, join(env.localBin, "goat2"));

      const sync = syncCliShims({
        bundledBinDir: env.bundledBin,
        localBinDir: env.localBin,
        platform: "darwin",
        expectedVersion: "2.4.0",
      });

      assert.equal(sync.results.find((r) => r.name === "goat2")?.action, "updated_symlink");
      assert.equal(sync.results.find((r) => r.name === "goat2-host")?.action, "linked");
      assert.equal(sync.results.find((r) => r.name === "goat2-pen")?.action, "linked");

      const after = inspectCliShims({
        bundledBinDir: env.bundledBin,
        localBinDir: env.localBin,
        platform: "darwin",
        expectedVersion: "2.4.0",
      });
      assert.equal(after.diagnostics.length, 0);
      assert.ok(after.entries.every((entry) => entry.status === "symlink_current"));
    } finally {
      env.cleanup();
    }
  });

  it("parses JSON and plain-text CLI version outputs cleanly", () => {
    assert.equal(parseCliVersionOutput('{"version":"0.2.5+abc123"}\n'), "0.2.5+abc123");
    assert.equal(parseCliVersionOutput("goat2-host 0.3.1-nightly.4\n"), "0.3.1-nightly.4");
    assert.equal(parseCliVersionOutput("   \n"), null);
  });
});

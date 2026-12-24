import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  closeSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { describe, it } from "node:test";

import {
  CLI_SHIM_LOCK_NAME,
  cliShimTargetChannel,
  othersCanReplace,
  inspectCliShims,
  parseCliVersionOutput,
  syncCliShims,
  syncCliShimsAtStartup,
} from "./cliShim.ts";

/**
 * A FIFO a fake shim reads its go line from. Opened read-write here, which never blocks (a write-only open waits for a
 * reader), so a shim that never runs fails the test instead of hanging it; the line waits in the FIFO until the shim
 * reads it.
 */
function openGate(path: string): number {
  execFileSync("mkfifo", [path]);
  return openSync(path, "r+");
}

function makeTempEnv(): { root: string; localBin: string; bundledBin: string; cleanup: () => void } {
  const root = mkdtempSync(join(tmpdir(), "goat2-clishim-test-"));
  const localBin = join(root, ".local", "bin");
  const bundledBin = join(root, "GOAT 2.app", "Contents", "Resources", "bin");
  mkdirSync(localBin, { recursive: true });
  mkdirSync(bundledBin, { recursive: true });
  for (const name of ["goat2", "goat2-host", "goat2-pen", "goat2-pen-rust"]) {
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

function makeChannelEnv(): {
  root: string;
  localBin: string;
  bin: (app: string) => string;
  resources: (app: string) => string;
  cleanup: () => void;
} {
  const root = mkdtempSync(join(tmpdir(), "goat2-clishim-channel-"));
  const localBin = join(root, ".local", "bin");
  mkdirSync(localBin, { recursive: true });
  const resources = (app: string) => join(root, "Applications", app, "Contents", "Resources");
  const bin = (app: string) => join(resources(app), "bin");
  for (const app of ["GOAT 2 (Dev).app", "GOAT 2 (Nightly).app", "GOAT 2.app"]) {
    mkdirSync(bin(app), { recursive: true });
    for (const name of ["goat2", "goat2-host", "goat2-pen", "goat2-pen-rust"]) {
      writeFileSync(join(bin(app), name), app + ":" + name, { mode: 0o755 });
    }
  }
  return { root, localBin, bin, resources, cleanup: () => rmSync(root, { recursive: true, force: true }) };
}

const DEV = "GOAT 2 (Dev).app";
const NIGHTLY = "GOAT 2 (Nightly).app";
const RELEASE = "GOAT 2.app";

describe("cliShim channel precedence", () => {
  it("names the channel of a GOAT 2 app path and nothing else", () => {
    assert.equal(cliShimTargetChannel("/Applications/GOAT 2 (Dev).app/Contents/Resources/bin/goat2"), "dev");
    assert.equal(cliShimTargetChannel("/Applications/GOAT 2 (Nightly).app/Contents/Resources/bin/goat2"), "nightly");
    assert.equal(cliShimTargetChannel("/Applications/GOAT 2.app/Contents/Resources/bin/goat2"), "stable");
    assert.equal(cliShimTargetChannel("/Users/me/src/goat/target/release/goat2"), null);
  });

  it("Nightly repoints links into the Dev app, links missing shims, and keeps a regular file", () => {
    const env = makeChannelEnv();
    try {
      symlinkSync(join(env.bin(DEV), "goat2"), join(env.localBin, "goat2"));
      writeFileSync(join(env.localBin, "goat2-pen"), "hand-built pen", { mode: 0o755 });
      const sync = syncCliShims({ bundledBinDir: env.bin(NIGHTLY), localBinDir: env.localBin, platform: "darwin", channel: "nightly", readVersion: () => null });
      assert.equal(sync.results.find((r) => r.name === "goat2")?.action, "updated_symlink");
      assert.equal(sync.results.find((r) => r.name === "goat2-host")?.action, "linked");
      assert.equal(sync.results.find((r) => r.name === "goat2-pen")?.action, "skipped_regular_file");
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(NIGHTLY), "goat2"));
      assert.equal(readlinkSync(join(env.localBin, "goat2-host")), join(env.bin(NIGHTLY), "goat2-host"));
      assert.equal(readFileSync(join(env.localBin, "goat2-pen"), "utf8"), "hand-built pen");
    } finally {
      env.cleanup();
    }
  });

  it("Dev never takes links that point into the Nightly or Release app", () => {
    const env = makeChannelEnv();
    try {
      symlinkSync(join(env.bin(NIGHTLY), "goat2"), join(env.localBin, "goat2"));
      symlinkSync(join(env.bin(RELEASE), "goat2-host"), join(env.localBin, "goat2-host"));
      const sync = syncCliShims({ bundledBinDir: env.bin(DEV), localBinDir: env.localBin, platform: "darwin", channel: "dev" });
      assert.equal(sync.results.find((r) => r.name === "goat2")?.action, "skipped_other_channel");
      assert.equal(sync.results.find((r) => r.name === "goat2-host")?.action, "skipped_other_channel");
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(NIGHTLY), "goat2"));
      assert.equal(readlinkSync(join(env.localBin, "goat2-host")), join(env.bin(RELEASE), "goat2-host"));
      assert.ok(sync.diagnostics.some((d) => d.includes("points to the nightly app; this dev app left it untouched")));
    } finally {
      env.cleanup();
    }
  });

  it("Nightly leaves a Release link alone and Release takes a Nightly link", () => {
    const env = makeChannelEnv();
    try {
      symlinkSync(join(env.bin(RELEASE), "goat2"), join(env.localBin, "goat2"));
      symlinkSync(join(env.bin(NIGHTLY), "goat2-host"), join(env.localBin, "goat2-host"));
      const nightly = syncCliShims({ bundledBinDir: env.bin(NIGHTLY), localBinDir: env.localBin, platform: "darwin", channel: "nightly" });
      assert.equal(nightly.results.find((r) => r.name === "goat2")?.action, "skipped_other_channel");
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(RELEASE), "goat2"));
      const release = syncCliShims({ bundledBinDir: env.bin(RELEASE), localBinDir: env.localBin, platform: "darwin", channel: "stable" });
      assert.equal(release.results.find((r) => r.name === "goat2-host")?.action, "updated_symlink");
      assert.equal(readlinkSync(join(env.localBin, "goat2-host")), join(env.bin(RELEASE), "goat2-host"));
    } finally {
      env.cleanup();
    }
  });

  it("repairs a dangling link and an older path of its own channel, and keeps a live link outside any GOAT 2 app", () => {
    const env = makeChannelEnv();
    try {
      symlinkSync(join(env.root, "Volumes", NIGHTLY, "Contents", "Resources", "bin", "goat2"), join(env.localBin, "goat2"));
      symlinkSync(join(env.root, "gone", "versions", "1.0.0", "goat2-host"), join(env.localBin, "goat2-host"));
      const handBuild = join(env.root, "src", "target", "release", "goat2-pen");
      mkdirSync(dirname(handBuild), { recursive: true });
      writeFileSync(handBuild, "hand build", { mode: 0o755 });
      symlinkSync(handBuild, join(env.localBin, "goat2-pen"));
      const sync = syncCliShims({ bundledBinDir: env.bin(DEV), localBinDir: env.localBin, platform: "darwin", channel: "dev" });
      // Both the Nightly path and the version folder are gone: any channel may repair a dangling link.
      assert.equal(sync.results.find((r) => r.name === "goat2")?.action, "updated_symlink");
      assert.equal(sync.results.find((r) => r.name === "goat2-host")?.action, "updated_symlink");
      assert.equal(sync.results.find((r) => r.name === "goat2-pen")?.action, "skipped_foreign_symlink");
      assert.equal(readlinkSync(join(env.localBin, "goat2-pen")), handBuild);

      const olderNightly = join(env.root, "Old", NIGHTLY, "Contents", "Resources", "bin");
      mkdirSync(olderNightly, { recursive: true });
      writeFileSync(join(olderNightly, "goat2"), "older nightly", { mode: 0o755 });
      rmSync(join(env.localBin, "goat2"));
      symlinkSync(join(olderNightly, "goat2"), join(env.localBin, "goat2"));
      const nightly = syncCliShims({ bundledBinDir: env.bin(NIGHTLY), localBinDir: env.localBin, platform: "darwin", channel: "nightly" });
      assert.equal(nightly.results.find((r) => r.name === "goat2")?.action, "updated_symlink");
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(NIGHTLY), "goat2"));
    } finally {
      env.cleanup();
    }
  });
});

describe("cliShim startup sync", () => {
  const startup = async (env: ReturnType<typeof makeChannelEnv>, overrides: Partial<Parameters<typeof syncCliShimsAtStartup>[0]>) => {
    const lines: string[] = [];
    const outcome = await syncCliShimsAtStartup({
      packaged: true,
      platform: "darwin",
      channel: "nightly",
      resourcesPath: env.resources(NIGHTLY),
      homeDir: env.root,
      expectedVersion: null,
      runningServiceHost: false,
      readVersion: () => null,
      log: (line) => lines.push(line),
      ...overrides,
    });
    return { outcome, lines };
  };

  it("an unpackaged run touches nothing in ~/.local/bin", async () => {
    const env = makeChannelEnv();
    try {
      symlinkSync(join(env.bin(DEV), "goat2"), join(env.localBin, "goat2"));
      const { outcome, lines } = await startup(env, { packaged: false });
      assert.equal(outcome, "skipped");
      assert.deepEqual(lines, []);
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(DEV), "goat2"));
      assert.throws(() => lstatSync(join(env.localBin, "goat2-host")));
    } finally {
      env.cleanup();
    }
  });

  it("a translocated macOS copy only reports", async () => {
    const env = makeChannelEnv();
    try {
      symlinkSync(join(env.bin(DEV), "goat2"), join(env.localBin, "goat2"));
      const translocated = join(env.root, "private", "var", "folders", "AppTranslocation", "X", "d", NIGHTLY, "Contents", "Resources");
      assert.equal((await startup(env, { resourcesPath: translocated })).outcome, "inspected");
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(DEV), "goat2"));
      assert.throws(() => lstatSync(join(env.localBin, "goat2-host")));
    } finally {
      env.cleanup();
    }
  });

  it("a packaged Nightly on macOS moves the CLI off the Dev app and logs what it changed", async () => {
    const env = makeChannelEnv();
    try {
      symlinkSync(join(env.bin(DEV), "goat2"), join(env.localBin, "goat2"));
      const { outcome, lines } = await startup(env, {});
      assert.equal(outcome, "synced");
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(NIGHTLY), "goat2"));
      assert.equal(readlinkSync(join(env.localBin, "goat2-pen")), join(env.bin(NIGHTLY), "goat2-pen"));
      assert.ok(lines.some((line) => line.startsWith("cli-shim: updated_symlink ") && line.includes(DEV)));
      // The repaired link's "points to ... instead of bundled" diagnostic is not logged after the repair.
      assert.ok(!lines.some((line) => line.includes("instead of bundled")));
    } finally {
      env.cleanup();
    }
  });

  it("main.ts runs the startup sync once the host is ready, with the packaged flag and the build channel", () => {
    const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
    assert.match(main, /syncCliShimsAtStartup\(\{\s*packaged: app\.isPackaged,\s*platform: process\.platform,\s*channel: CHANNEL\.channel,/);
    assert.match(main, /if \(hostReady\(state\)\) syncCliShimsOnce\(state\);/);
  });

  // P4-A: the startup sync runs in Electron's main process after the first paint; a regular-file shim's `version`
  // (up to 2 s per flag) must run as a child the event loop does not wait on, or the app's windows freeze meanwhile.
  it("reads a regular-file shim's version without blocking the event loop", { skip: process.platform === "win32", timeout: 20_000 }, async () => {
    const env = makeChannelEnv();
    let gate: number | undefined;
    try {
      // The shim answers only once the test releases it through a FIFO: no timing in the test.
      const go = join(env.root, "go");
      gate = openGate(go);
      const shim = join(env.localBin, "goat2-host");
      writeFileSync(shim, `#!/bin/sh\nread _ < '${go}'\necho '{"version":"9.9.9"}'\n`, { mode: 0o755 });
      const lines: string[] = [];
      const pending = syncCliShimsAtStartup({
        packaged: true,
        platform: "darwin",
        channel: "nightly",
        resourcesPath: env.resources(NIGHTLY),
        homeDir: env.root,
        expectedVersion: "1.0.0",
        runningServiceHost: false,
        log: (line) => lines.push(line),
      });
      let settled = false;
      void pending.then(() => {
        settled = true;
      });
      // The loop turns while the shim's version waits (it cannot answer before the gate opens); a synchronous probe
      // would hold the loop inside the call above.
      await new Promise((turn) => setImmediate(turn));
      assert.equal(settled, false, "the sync waits for the version without holding the event loop");
      writeSync(gate, "go\n");
      assert.equal(await pending, "synced");
      assert.ok(
        lines.some((line) => line.includes("goat2-host version 9.9.9 != bundled 1.0.0")),
        `the version read in the background decides the diagnostic: ${lines.join(" | ")}`,
      );
      // A regular file is never replaced.
      assert.equal(readFileSync(shim, "utf8").includes("9.9.9"), true);
    } finally {
      if (gate !== undefined) closeSync(gate);
      env.cleanup();
    }
  });

  it("reads the running-service guard after the background version reads", { skip: process.platform === "win32", timeout: 20_000 }, async () => {
    const env = makeChannelEnv();
    let gate: number | undefined;
    try {
      // A stale goat2-host link the sync would move, and a regular-file goat2-pen whose version waits on a FIFO.
      const go = join(env.root, "go");
      gate = openGate(go);
      symlinkSync(join(env.bin(DEV), "goat2-host"), join(env.localBin, "goat2-host"));
      writeFileSync(join(env.localBin, "goat2-pen"), `#!/bin/sh\nread _ < '${go}'\necho 1.0.0\n`, { mode: 0o755 });
      let serviceAttached = false;
      const pending = syncCliShimsAtStartup({
        packaged: true,
        platform: "darwin",
        channel: "nightly",
        resourcesPath: env.resources(NIGHTLY),
        homeDir: env.root,
        expectedVersion: "1.0.0",
        runningServiceHost: () => serviceAttached,
        log: () => {},
      });
      // A service host attaches while the version reads run.
      serviceAttached = true;
      writeSync(gate, "go\n");
      assert.equal(await pending, "synced");
      assert.equal(readlinkSync(join(env.localBin, "goat2-host")), join(env.bin(DEV), "goat2-host"), "a service attached meanwhile guards it");
    } finally {
      if (gate !== undefined) closeSync(gate);
      env.cleanup();
    }
  });

  it("gives the version probe a closed stdin", { skip: process.platform === "win32" }, async () => {
    const env = makeChannelEnv();
    try {
      // Prints its version only after stdin ends; with an open stdin the probe times out and reads no version.
      writeFileSync(join(env.localBin, "goat2"), "#!/bin/sh\ncat >/dev/null\necho 7.7.7\n", { mode: 0o755 });
      const lines: string[] = [];
      await syncCliShimsAtStartup({
        packaged: true,
        platform: "darwin",
        channel: "nightly",
        resourcesPath: env.resources(NIGHTLY),
        homeDir: env.root,
        expectedVersion: "1.0.0",
        runningServiceHost: false,
        log: (line) => lines.push(line),
      });
      assert.ok(lines.some((line) => line.includes("goat2 version 7.7.7 != bundled 1.0.0")), lines.join(" | "));
    } finally {
      env.cleanup();
    }
  });
});

describe("cliShim on Linux", { skip: process.platform === "win32" }, () => {
  const EXE = { nightly: "goat2-desktop-nightly", stable: "goat2-desktop" } as const;
  /** Unpacked release folders as the Linux archive lays them out, and an empty home. */
  function makeLinuxEnv() {
    const root = mkdtempSync(join(tmpdir(), "goat2-clishim-linux-"));
    const localBin = join(root, "home", ".local", "bin");
    const unpack = (name: string, channel: "nightly" | "stable"): string => {
      const app = join(root, name);
      mkdirSync(join(app, "resources", "bin"), { recursive: true });
      writeFileSync(join(app, EXE[channel]), "electron", { mode: 0o755 });
      for (const bin of ["goat2", "goat2-host", "goat2-pen", "goat2-pen-rust"]) {
        writeFileSync(join(app, "resources", "bin", bin), name + ":" + bin, { mode: 0o755 });
      }
      return app;
    };
    const start = async (app: string, channel: "dev" | "nightly" | "stable", check?: (folder: string) => boolean) => {
      const lines: string[] = [];
      const outcome = await syncCliShimsAtStartup({
        packaged: true, platform: "linux", channel, resourcesPath: join(app, "resources"), homeDir: join(root, "home"),
        expectedVersion: null, runningServiceHost: false, readVersion: () => null, log: (line) => lines.push(line),
        othersCanReplace: check ?? (() => false),
      });
      return { outcome, lines };
    };
    const goat2 = join(localBin, "goat2");
    const cli = (app: string) => join(app, "resources", "bin", "goat2");
    return { root, localBin, goat2, unpack, start, cli, cleanup: () => rmSync(root, { recursive: true, force: true }) };
  }

  it("links goat2 alone, and a second start changes nothing", async () => {
    const env = makeLinuxEnv();
    try {
      const app = env.unpack("app", "nightly");
      const first = await env.start(app, "nightly");
      assert.equal(first.outcome, "synced");
      assert.equal(readlinkSync(env.goat2), env.cli(app));
      // goat2-host and goat2-pen on PATH would look like an installed server to a computer that connects.
      assert.deepEqual(readdirSync(env.localBin), ["goat2"]);
      assert.ok(first.lines.some((line) => line.startsWith("cli-shim: linked ")));
      const before = lstatSync(env.goat2);
      const second = await env.start(app, "nightly");
      assert.deepEqual([second.outcome, second.lines], ["synced", []]);
      assert.equal(lstatSync(env.goat2).ino, before.ino);
    } finally {
      env.cleanup();
    }
  });

  it("follows the app to a new folder, and Release keeps the command over Nightly until it is gone", async () => {
    const env = makeLinuxEnv();
    try {
      const old = env.unpack("nightly-1", "nightly");
      const next = env.unpack("nightly-2", "nightly");
      const release = env.unpack("release", "stable");
      await env.start(old, "nightly");
      await env.start(next, "nightly");
      assert.equal(readlinkSync(env.goat2), env.cli(next));
      await env.start(release, "stable");
      assert.equal(readlinkSync(env.goat2), env.cli(release));
      const kept = await env.start(next, "nightly");
      assert.equal(readlinkSync(env.goat2), env.cli(release));
      assert.ok(kept.lines.some((line) => line.includes("points to the stable app; this nightly app left it untouched")), kept.lines.join(" | "));
      rmSync(release, { recursive: true });
      await env.start(next, "nightly");
      assert.equal(readlinkSync(env.goat2), env.cli(next));
    } finally {
      env.cleanup();
    }
  });

  it("never replaces a goat2 that is not a GOAT desktop app's", async () => {
    const env = makeLinuxEnv();
    try {
      const app = env.unpack("app", "stable");
      mkdirSync(env.localBin, { recursive: true });
      writeFileSync(env.goat2, "someone's program", { mode: 0o755 });
      await env.start(app, "stable");
      assert.equal(readFileSync(env.goat2, "utf8"), "someone's program");
      const server = join(env.root, "home", ".local", "share", "goat2-host", "versions", "v1", "goat2");
      const lookalike = join(env.root, "other", "resources", "bin", "goat2");
      for (const live of [server, lookalike]) {
        mkdirSync(dirname(live), { recursive: true });
        writeFileSync(live, "live", { mode: 0o755 });
      }
      // The last two lead nowhere: a drive that is not there now, and a server version that was removed.
      for (const target of [server, lookalike, "/mnt/usb/goat2", join(dirname(server), "..", "v0", "goat2")]) {
        rmSync(env.goat2);
        symlinkSync(target, env.goat2);
        const { lines } = await env.start(app, "stable");
        assert.equal(readlinkSync(env.goat2), target);
        assert.ok(lines.some((line) => line.includes("left it untouched")), lines.join(" | "));
      }
    } finally {
      env.cleanup();
    }
  });

  it("never links an app another account could replace", async () => {
    const env = makeLinuxEnv();
    try {
      const app = env.unpack("app", "nightly");
      const { outcome, lines } = await env.start(app, "nightly", othersCanReplace);
      // The test's own folder lies in the shared temporary folder.
      if (tmpdir() === "/tmp") {
        assert.equal(outcome, "inspected");
        assert.ok(lines.some((line) => line.includes("other accounts on this computer can write to its folder or one above it: " + app)), lines.join(" | "));
        assert.throws(() => lstatSync(env.goat2));
      }
      assert.equal(othersCanReplace("/usr/bin"), false);
      assert.equal(othersCanReplace(join(app, "gone")), true);
      const mine = lstatSync(app);
      const home = mkdtempSync(join(homedir(), ".goat2-clishim-"));
      try {
        for (const [mode, unsafe] of [[0o755, false], [0o775, mine.uid !== mine.gid], [0o777, true], [0o1777, true]] as const) {
          chmodSync(home, mode);
          mkdirSync(join(home, "app"), { recursive: true });
          assert.equal(othersCanReplace(join(home, "app")), unsafe, mode.toString(8));
        }
        chmodSync(home, 0o775);
        assert.equal(othersCanReplace(home, mine.uid, mine.gid + 1), true, "a group of others may write");
        chmodSync(home, 0o755);
        mkdirSync(join(home, "bare", "resources", "bin"), { recursive: true });
        writeFileSync(join(home, "bare", EXE.stable), "electron");
        writeFileSync(join(home, "bare", "resources", "bin", "goat2"), "cli");
        chmodSync(join(home, "bare", "resources", "bin"), 0o777);
        assert.equal((await env.start(join(home, "bare"), "stable", othersCanReplace)).outcome, "inspected");
        assert.throws(() => lstatSync(env.goat2));
        chmodSync(join(home, "bare", "resources", "bin"), 0o755);
        assert.equal((await env.start(join(home, "bare"), "stable", othersCanReplace)).outcome, "synced");
        assert.equal(othersCanReplace(home, mine.uid + 1, mine.gid), true, "it belongs to someone else");
      } finally {
        rmSync(home, { recursive: true });
      }
    } finally {
      env.cleanup();
    }
  });

  it("only reports outside an unpacked release folder", async () => {
    const env = makeLinuxEnv();
    try {
      const mounted = env.unpack(join(".mount_GOATx1", "app"), "stable");
      const bare = env.unpack("bare", "stable");
      rmSync(join(bare, EXE.stable));
      for (const app of [mounted, bare]) assert.equal((await env.start(app, "stable")).outcome, "inspected");
      assert.throws(() => lstatSync(env.goat2));
    } finally {
      env.cleanup();
    }
  });
});

describe("cliShim sync under concurrent starts", () => {
  it("a second app starting while one syncs changes nothing, and the first one's links stand", () => {
    const env = makeChannelEnv();
    try {
      let releaseDuringDev: ReturnType<typeof syncCliShims> | null = null;
      const dev = syncCliShims({
        bundledBinDir: env.bin(DEV),
        localBinDir: env.localBin,
        platform: "darwin",
        channel: "dev",
        beforeWrite: () => {
          releaseDuringDev ??= syncCliShims({ bundledBinDir: env.bin(RELEASE), localBinDir: env.localBin, platform: "darwin", channel: "stable" });
        },
      });
      assert.equal(releaseDuringDev!.busy, true);
      assert.deepEqual(releaseDuringDev!.results, []);
      assert.ok(releaseDuringDev!.diagnostics.some((d) => d.includes("Another GOAT 2 app is updating the CLI links")));
      assert.ok(dev.results.every((r) => r.action === "linked"));
      // The lock is released: the later Release start takes the Dev links over.
      assert.throws(() => lstatSync(join(env.localBin, CLI_SHIM_LOCK_NAME)));
      const release = syncCliShims({ bundledBinDir: env.bin(RELEASE), localBinDir: env.localBin, platform: "darwin", channel: "stable" });
      assert.equal(release.busy, undefined);
      assert.ok(release.results.every((r) => r.action === "updated_symlink"));
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(RELEASE), "goat2"));
    } finally {
      env.cleanup();
    }
  });

  it("keeps a file or link that appears after inspection", () => {
    const env = makeChannelEnv();
    try {
      symlinkSync(join(env.bin(DEV), "goat2-host"), join(env.localBin, "goat2-host"));
      const sync = syncCliShims({
        bundledBinDir: env.bin(NIGHTLY),
        localBinDir: env.localBin,
        platform: "darwin",
        channel: "nightly",
        beforeWrite: (entry) => {
          // A person installs their own goat2 meanwhile; another installer swaps goat2-host to the Release app.
          if (entry.name === "goat2") writeFileSync(entry.shimPath, "user goat2", { mode: 0o755 });
          if (entry.name === "goat2-host") {
            rmSync(entry.shimPath);
            symlinkSync(join(env.bin(RELEASE), "goat2-host"), entry.shimPath);
          }
        },
      });
      assert.equal(sync.results.find((r) => r.name === "goat2")?.action, "skipped_changed");
      assert.equal(sync.results.find((r) => r.name === "goat2-host")?.action, "skipped_changed");
      assert.equal(sync.results.find((r) => r.name === "goat2-pen")?.action, "linked");
      assert.equal(readFileSync(join(env.localBin, "goat2"), "utf8"), "user goat2");
      assert.equal(readlinkSync(join(env.localBin, "goat2-host")), join(env.bin(RELEASE), "goat2-host"));
      assert.ok(sync.diagnostics.some((d) => d.includes("changed while GOAT 2 was updating it")));
      assert.deepEqual(readdirSync(env.localBin).filter((name) => name.includes(".goat2-tmp-")), []);
    } finally {
      env.cleanup();
    }
  });

  it("takes over a lock left by a crashed app once it is stale, and only then", () => {
    const env = makeChannelEnv();
    try {
      const lockPath = join(env.localBin, CLI_SHIM_LOCK_NAME);
      writeFileSync(lockPath, "");
      const fresh = syncCliShims({ bundledBinDir: env.bin(NIGHTLY), localBinDir: env.localBin, platform: "darwin", channel: "nightly" });
      assert.equal(fresh.busy, true);
      assert.throws(() => lstatSync(join(env.localBin, "goat2")));
      const old = new Date(Date.now() - 10 * 60_000);
      utimesSync(lockPath, old, old);
      const stale = syncCliShims({ bundledBinDir: env.bin(NIGHTLY), localBinDir: env.localBin, platform: "darwin", channel: "nightly" });
      assert.equal(stale.busy, undefined);
      assert.equal(readlinkSync(join(env.localBin, "goat2")), join(env.bin(NIGHTLY), "goat2"));
      assert.throws(() => lstatSync(lockPath));
    } finally {
      env.cleanup();
    }
  });
});

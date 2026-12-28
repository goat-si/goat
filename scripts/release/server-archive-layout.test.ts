import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { chmod, copyFile, lstat, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { packagePlatformRelease, writeLegacyBrowserHelperStandIns, writeLegacyEngineHelperStandIns, writeLegacyForgeHelperStandIns, writeLegacyNodeStandIns } from "./package-platform-release.ts";
import { releaseServerArchiveEntries, requiredServerArchiveEntries } from "./release-types.ts";
import { gzipHelp, releaseTarInputs, seedCrossPlatformRepo } from "./release-test-fixtures.ts";
import { buildMinimalElfBuffer } from "./verify-binary-format.ts";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import {
  LEGACY_BROWSER_HELPER_ENTRIES,
  LEGACY_ENGINE_HELPER_ENTRIES,
  LEGACY_FORGE_HELPER_ENTRIES,
  legacyNodeEntries,
  legacyNodeStandInRelPath,
  legacyNodeStandInSource,
  legacyUpdateCompatEntries,
  CUA_DRIVER_BUNDLE_PLATFORMS,
  GOAT2_LINUX_CUA_BINARIES,
  GOAT2_LINUX_CUA_ENTRIES,
  GOAT2_ASIDE_ACP_BINARY,
  GOAT2_SANDBOX_BINARY,
  GOAT2_WINDOWS_CUA_ENTRIES,
  isCuaDriverBundled,
  parseIncludeLinuxCuaEnv,
  serverCuaDriverBinaries,
  serverCuaDriverEntries,
  THIRD_PARTY_NOTICES_FILE,
} from "./server-archive-layout.ts";

describe("WL-202 server-archive-layout Linux CUA bundling toggle", () => {
  it("keeps Linux CUA disabled by default so existing glibc 2.28 floor checks stay intact", () => {
    assert.deepEqual(CUA_DRIVER_BUNDLE_PLATFORMS, ["windows"]);
    assert.equal(isCuaDriverBundled("windows"), true);
    assert.equal(isCuaDriverBundled("linux"), false);
    assert.equal(isCuaDriverBundled("macos"), false);

    assert.deepEqual(serverCuaDriverEntries("windows"), GOAT2_WINDOWS_CUA_ENTRIES);
    assert.deepEqual(serverCuaDriverBinaries("windows"), GOAT2_WINDOWS_CUA_ENTRIES);
    assert.deepEqual(serverCuaDriverEntries("linux"), []);
    assert.deepEqual(serverCuaDriverBinaries("linux"), []);
    assert.deepEqual(serverCuaDriverEntries("macos"), []);
    assert.deepEqual(serverCuaDriverBinaries("macos"), []);
  });

  it("cleanly toggles Linux CUA entries and binaries when includeLinuxCua is explicitly enabled", () => {
    const optIn = { includeLinuxCua: true } as const;
    assert.equal(isCuaDriverBundled("linux", optIn), true);
    assert.deepEqual(serverCuaDriverEntries("linux", optIn), GOAT2_LINUX_CUA_ENTRIES);
    assert.deepEqual(serverCuaDriverBinaries("linux", optIn), GOAT2_LINUX_CUA_BINARIES);
    assert.deepEqual(GOAT2_LINUX_CUA_BINARIES, ["cua-driver", "cua-cursor-theme"]);

    // Windows and macOS behavior remain unchanged under the Linux opt-in flag
    assert.equal(isCuaDriverBundled("windows", optIn), true);
    assert.deepEqual(serverCuaDriverEntries("windows", optIn), GOAT2_WINDOWS_CUA_ENTRIES);
    assert.equal(isCuaDriverBundled("macos", optIn), false);
    assert.deepEqual(serverCuaDriverEntries("macos", optIn), []);
  });

  it("parses GOAT2_BUNDLE_LINUX_CUA strictly (defaults to false)", () => {
    assert.equal(parseIncludeLinuxCuaEnv({}), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "" }), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "0" }), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "false" }), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "yes" }), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "1" }), true);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "true" }), true);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: " TRUE " }), true);
  });
});

describe("build-goat2-server-archive.sh release parity", () => {
  it("builds goat2-host with --features goat2-host/semantic-onnx-dynamic for glibc 2.28 safety", () => {
    const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
    const scriptPath = path.join(repoRoot, "scripts", "build-goat2-server-archive.sh");
    const script = readFileSync(scriptPath, "utf8");
    const cargoBuildLine = script
      .split("\n")
      .find((line) => line.includes("cargo build") && line.includes("goat2-host"));
    assert.ok(cargoBuildLine, "expected cargo build invocation for goat2-host");
    assert.match(
      cargoBuildLine,
      /--features\s+goat2-host\/semantic-onnx-dynamic\b/,
      `expected --features goat2-host/semantic-onnx-dynamic in: ${cargoBuildLine}`,
    );
  });
});

describe("THIRD-PARTY-NOTICES.txt", () => {
  const shipped = [["linux", "x64"], ["linux", "arm64"], ["darwin", "arm64"], ["windows", "x64"], ["windows", "arm64"]] as const;
  it("is in every new archive, and no installer or updater asks for it, so older archives still install", () => {
    for (const [platform, arch] of shipped) {
      assert.ok(releaseServerArchiveEntries(platform, arch).includes(THIRD_PARTY_NOTICES_FILE), `${platform}-${arch}`);
      assert.equal(requiredServerArchiveEntries(platform, arch).includes(THIRD_PARTY_NOTICES_FILE), false, `${platform}-${arch}`);
    }
    for (const path of ["../install-goat2-server.sh", "../install-goat2-server.ps1", "../../crates/goat2-host-service/src/update/server_archive.rs"]) {
      assert.equal(readFileSync(new URL(path, import.meta.url), "utf8").includes(THIRD_PARTY_NOTICES_FILE), false, path);
    }
  });

  it("reaches every packaging job, the macOS app before it is signed, and the release page", () => {
    const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
    const devApp = read("../build-dev-app.sh").split("\n");
    const line = (part: string) => devApp.findIndex((text) => text.includes(part));
    assert.ok(line("pnpm install --frozen-lockfile") < line("scripts/release/third-party-notices.ts"));
    assert.ok(line(`"$RES/${THIRD_PARTY_NOTICES_FILE}"`) > 0 && line(`"$RES/${THIRD_PARTY_NOTICES_FILE}"`) < line("node apps/desktop/scripts/sign-macos-ad-hoc.ts \"${SIGN_APP_ARGS[@]}\""));
    assert.match(read("../build-goat2-server-archive.sh"), /scripts\/release\/third-party-notices\.ts/u);
    for (const [workflow, jobs] of [["goat2-release.yml", ["desktop_mac", "desktop_other", "assemble"]], ["goat2-windows-release.yml", ["desktop_windows"]]] as const) {
      const text = read(`../../.github/workflows/${workflow}`);
      const body = (job: string) => text.split(new RegExp(`^  ${job}:$`, "mu"))[1]?.split(/^  [a-z_]+:$/mu)[0] ?? "";
      assert.match(body("third_party_notices"), /node scripts\/release\/third-party-notices\.ts/u, workflow);
      for (const job of jobs) {
        assert.match(body(job), /needs: \[[^\]]*third_party_notices/u, `${workflow} ${job} needs`);
        assert.match(body(job), /name: third-party-notices\n\s+path: build/u, `${workflow} ${job} download`);
      }
    }
    assert.match(read("../../.github/workflows/goat2-release.yml"), /cp build\/THIRD-PARTY-NOTICES\.txt release\//u);
  });
});

describe("sandbox launcher goat2-sandbox-exec", () => {
  it("is in every new Linux and macOS archive, stays optional for installers and updaters, and never ships on Windows", () => {
    for (const [platform, arch, ships] of [["linux", "x64", true], ["linux", "arm64", true], ["darwin", "arm64", true], ["windows", "x64", false], ["windows", "arm64", false]] as const) {
      assert.equal(releaseServerArchiveEntries(platform, arch).some((rel) => rel.startsWith(GOAT2_SANDBOX_BINARY)), ships, `${platform}-${arch}`);
      assert.equal(requiredServerArchiveEntries(platform, arch).some((rel) => rel.startsWith(GOAT2_SANDBOX_BINARY)), false, `${platform}-${arch}`);
    }
  });

  it("build-dev-app.sh builds the sandbox launcher with goat2-host, refuses a build without it and copies it in before signing", async () => {
    const script = await readFile(new URL("../build-dev-app.sh", import.meta.url), "utf8");
    const build = script.replaceAll("\\\n", " ").split("\n").find((line) => line.includes("cargo build --release") && line.includes("-p goat2-host"));
    assert.match(build ?? "", / -p goat2-sandbox /u);
    const lines = script.split("\n");
    const at = (start: string) => lines.findIndex((line) => line.startsWith(start));
    const copy = at('install -m 755 "$SANDBOX_BIN" "$RES/bin/goat2-sandbox-exec"');
    assert.ok(copy > 0 && copy < at("node apps/desktop/scripts/sign-macos-ad-hoc.ts"), "copied before the app is signed");

    // The two lines that find the built launcher, run on their own.
    const find = lines.slice(at("SANDBOX_BIN="), at("SANDBOX_BIN=") + 2).join("\n");
    const work = await mkdtemp(join(tmpdir(), "goat2-dev-app-launcher-"));
    try {
      const run = () => spawnSync("bash", ["-euc", find], { env: { PATH: process.env["PATH"] ?? "", REPO: work, APP_NAME: "GOAT 2 (Dev)" }, encoding: "utf8" });
      const missing = run();
      assert.equal(missing.status, 1);
      assert.match(missing.stderr, /goat2-sandbox-exec is missing at .*: not building GOAT 2 \(Dev\)/u);
      await mkdir(join(work, "target", "release"), { recursive: true });
      await writeFile(join(work, "target", "release", GOAT2_SANDBOX_BINARY), "launcher");
      assert.equal(run().status, 0);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("a Linux server archive ships it executable, and none is built without it or with one for another arch", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-launcher-archive-"));
    try {
      const { repoRoot, binDir, serverRuntimeDir, pubKeyFile } = await seedCrossPlatformRepo(work, "linux", "x64");
      const launcher = join(binDir, GOAT2_SANDBOX_BINARY);
      let archives = 0;
      const build = () => packagePlatformRelease({
        platform: "linux", arch: "x64", channel: "stable", version: "1.0.0", sha: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
        binDir, outputDir: join(work, "out"), repoRoot, serverRuntimeDir, hostOnly: true, publicKeyFile: pubKeyFile,
      }, async (program, args) => {
        if (program === "gzip") return gzipHelp;
        assert.equal(program, "tar");
        const { parent, stem } = releaseTarInputs(args);
        assert.equal((await lstat(join(parent, stem, GOAT2_SANDBOX_BINARY))).mode & 0o777, 0o755);
        archives += 1;
        return { exitCode: 0, stdout: "", stderr: "" };
      });
      await chmod(launcher, 0o644);
      await build();
      await rm(launcher);
      await assert.rejects(build, /Missing required file for sandbox launcher goat2-sandbox-exec/u);
      await writeFile(launcher, buildMinimalElfBuffer("arm64"));
      await assert.rejects(build, /ELF architecture mismatch for sandbox launcher/u);
      assert.equal(archives, 1);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("build-goat2-server-archive.sh builds it and stops before packaging when it is missing", { skip: process.platform === "linux" ? false : "the script is Linux only" }, async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-server-archive-"));
    try {
      const repo = join(work, "repo");
      const stubs = join(work, "stubs");
      const log = join(work, "calls.log");
      await mkdir(join(repo, "scripts", "release"), { recursive: true });
      await mkdir(stubs);
      await copyFile(new URL("../build-goat2-server-archive.sh", import.meta.url), join(repo, "scripts", "build-goat2-server-archive.sh"));
      await writeFile(join(repo, "key.pem"), "key\n");
      for (const name of ["release/build-pen-rust.sh", "stage-speech-engine.sh"]) await writeFile(join(repo, "scripts", name), "exit 0\n");
      const stub = (name: string, body: string) => writeFile(join(stubs, name), `#!/bin/sh\necho "${name} $*" >> "$CALLS"\n${body}\n`, { mode: 0o755 });
      await stub("git", "echo a1b2c3d4e5f60718293a4b5c6d7e8f9012345678");
      await stub("pnpm", "");
      // cargo makes a binary only when it is asked for its package, and never the one DROP names.
      await stub("cargo", [
        "rm -rf target/release; mkdir -p target/release",
        'make_bin() { [ "${DROP:-}" = "$1" ] || : > "target/release/$1"; }',
        'case "$*" in *"-p goat2-sandbox"*) make_bin goat2-sandbox-exec ;; esac',
        'case "$*" in *"-p goat2-aside-acp"*) make_bin aside-acp ;; esac',
      ].join("\n"));
      await stub("node", 'case "$*" in *package-platform-release.ts*) : > "$OUT/goat2-host-linux-x64.tar.gz"; : > "$OUT/goat2-host-linux-arm64.tar.gz" ;; esac');
      const out = join(work, "out");
      await mkdir(out);
      const run = async (env: Record<string, string>) => {
        await writeFile(log, "");
        const result = spawnSync("bash", [join(repo, "scripts", "build-goat2-server-archive.sh"), out, "--public-key-file", join(repo, "key.pem")], {
          env: { PATH: `${stubs}:${process.env["PATH"] ?? ""}`, HOME: join(work, "home"), CI: "1", CALLS: log, OUT: out, ...env }, encoding: "utf8",
        });
        return { ...result, calls: await readFile(log, "utf8") };
      };
      for (const binary of [GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY]) {
        const missing = await run({ DROP: binary });
        assert.equal(missing.status, 1, missing.stderr);
        assert.ok(missing.stderr.includes(`${binary} was not built: no archive`), missing.stderr);
        assert.doesNotMatch(missing.calls, /package-platform-release/u);
      }
      const built = await run({});
      assert.equal(built.status, 0, built.stderr);
      assert.match(built.calls, /^cargo build --release --locked -p goat2-host .* -p goat2-sandbox$/mu);
      assert.match(built.calls, /package-platform-release\.ts --host-only/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("NE-3 legacy browser archive compatibility", () => {
  it("keeps the retired browser helper for old updaters on every supported target", async () => {
    for (const [platform, arch] of [["linux", "x64"], ["linux", "arm64"], ["darwin", "arm64"], ["windows", "x64"], ["windows", "arm64"]] as const) {
      for (const entry of LEGACY_BROWSER_HELPER_ENTRIES) {
        assert.ok(legacyUpdateCompatEntries(platform, arch).includes(entry));
        assert.ok(!requiredServerArchiveEntries(platform, arch).includes(entry));
      }
    }
    const dir = await mkdtemp(join(tmpdir(), "retired-browser-"));
    try {
      await writeLegacyBrowserHelperStandIns(dir);
      assert.deepEqual(JSON.parse(await readFile(join(dir, "browser-helper/package.json"), "utf8")), { name: "@goat2/browser-helper-retired", private: true });
      assert.ok((await lstat(join(dir, "browser-helper/node_modules/.retired"))).isFile());
      const child = spawnSync(process.execPath, [join(dir, "browser-helper/dist/main.js")], { encoding: "utf8" });
      assert.equal(child.status, 1);
      assert.equal(child.stderr, "the browser helper is retired\n");
    } finally { await rm(dir, { recursive: true, force: true }); }
  });
});

describe("EH-2 legacy engine archive compatibility", () => {
  it("keeps the retired engine helper for old updaters on every supported target", async () => {
    for (const [platform, arch] of [["linux", "x64"], ["linux", "arm64"], ["darwin", "arm64"], ["windows", "x64"], ["windows", "arm64"]] as const) {
      for (const entry of LEGACY_ENGINE_HELPER_ENTRIES) {
        assert.ok(legacyUpdateCompatEntries(platform, arch).includes(entry));
        assert.ok(!requiredServerArchiveEntries(platform, arch).includes(entry));
      }
    }
    const dir = await mkdtemp(join(tmpdir(), "retired-engine-"));
    try {
      await writeLegacyEngineHelperStandIns(dir);
      assert.deepEqual(JSON.parse(await readFile(join(dir, "engine-helper/package.json"), "utf8")), { name: "@goat2/engine-helper-retired", private: true });
      assert.ok((await lstat(join(dir, "engine-helper/node_modules/.retired"))).isFile());
      const child = spawnSync(process.execPath, [join(dir, "engine-helper/dist/main.js")], { encoding: "utf8" });
      assert.equal(child.status, 1);
      assert.equal(child.stderr, "the engine helper is retired\n");
    } finally { await rm(dir, { recursive: true, force: true }); }
  });
});

describe("Step 6B legacy forge archive compatibility", () => {
  it("ships inert stand-ins for old updaters on every target", async () => {
    for (const [platform, arch] of [["linux", "x64"], ["linux", "arm64"], ["darwin", "arm64"], ["windows", "x64"], ["windows", "arm64"]] as const) {
      for (const entry of LEGACY_FORGE_HELPER_ENTRIES) {
        assert.ok(legacyUpdateCompatEntries(platform, arch).includes(entry));
        assert.ok(!requiredServerArchiveEntries(platform, arch).includes(entry));
      }
    }
    const dir = await mkdtemp(join(tmpdir(), "retired-forge-"));
    try {
      await writeLegacyForgeHelperStandIns(dir);
      assert.deepEqual(JSON.parse(await readFile(join(dir, "forge-helper/package.json"), "utf8")), { name: "@goat2/forge-helper-retired", private: true });
      assert.ok((await lstat(join(dir, "forge-helper/node_modules/.retired"))).isFile());
      const child = spawnSync(process.execPath, [join(dir, "forge-helper/dist/main.js")], { encoding: "utf8" });
      assert.equal(child.status, 1);
      assert.equal(child.stderr, "the forge helper is retired\n");
    } finally { await rm(dir, { recursive: true, force: true }); }
  });
});

describe("retired server Node compatibility", () => {
  const targets = [["linux", "x64"], ["linux", "arm64"], ["darwin", "arm64"], ["windows", "x64"], ["windows", "arm64"]] as const;
  it("keeps both entries older updaters require on every target, and new hosts and installers require neither", () => {
    for (const [platform, arch] of targets) {
      assert.deepEqual(legacyNodeEntries(platform), [platform === "windows" ? "node/node.exe" : "node/bin/node", "node/LICENSE"]);
      for (const entry of legacyNodeEntries(platform)) {
        assert.ok(legacyUpdateCompatEntries(platform, arch).includes(entry));
        assert.ok(!requiredServerArchiveEntries(platform, arch).includes(entry));
      }
    }
  });

  it("writes a runnable copy of the staged goat2-screen-cell, and nothing without it", async () => {
    for (const platform of ["linux", "darwin", "windows"] as const) {
      const dir = await mkdtemp(join(tmpdir(), "retired-node-"));
      try {
        await assert.rejects(() => writeLegacyNodeStandIns(dir, platform), /goat2-screen-cell/u);
        await writeFile(join(dir, legacyNodeStandInSource(platform)), "signed screen cell");
        await writeLegacyNodeStandIns(dir, platform);
        const standIn = join(dir, legacyNodeStandInRelPath(platform));
        assert.equal(await readFile(standIn, "utf8"), "signed screen cell");
        if (platform !== "windows") assert.equal((await lstat(standIn)).mode & 0o777, 0o755);
        assert.match(await readFile(join(dir, "node/LICENSE"), "utf8"), /no longer ships Node\.js/u);
      } finally { await rm(dir, { recursive: true, force: true }); }
    }
  });
});

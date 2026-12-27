import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { after, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  type BuildInfo,
  expectedHostVersion,
  parseHostVersionOutput,
  parseWriteBuildInfoArgs,
  readHostCrateVersion,
  executableTarget,
  resolveHostVersion,
  runHostVersion,
  serializeBuildInfo,
  writeBuildInfoFromArgs,
} from "./write-build-info.ts";

const REPO_ROOT = resolve(fileURLToPath(new URL(".", import.meta.url)), "..", "..", "..");
const SHA = "0123456789abcdef0123456789abcdef01234567";
const scratch = mkdtempSync(join(tmpdir(), "goat2-build-info-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));

function fakeRepo(name: string, cargoToml: string): string {
  const root = join(scratch, name);
  mkdirSync(join(root, "crates", "goat2-host"), { recursive: true });
  writeFileSync(join(root, "crates", "goat2-host", "Cargo.toml"), cargoToml);
  return root;
}

function fakeBinary(name: string, contents: string): string {
  const file = join(scratch, name);
  writeFileSync(file, contents);
  return file;
}

describe("expectedHostVersion mirrors goat2-host server::version()", () => {
  test("a stamped GOAT2_BUILD_VERSION wins", () => {
    assert.equal(expectedHostVersion({ buildVersion: "goat2-v2.1.0", buildCommit: SHA, crateVersion: "0.0.0" }), "goat2-v2.1.0");
  });
  test("an empty build version falls back to crate version plus sha12", () => {
    assert.equal(expectedHostVersion({ buildVersion: "", buildCommit: SHA, crateVersion: "0.0.0" }), "0.0.0+0123456789ab");
  });
  test("no stamp at all is the crate version", () => {
    assert.equal(expectedHostVersion({ buildCommit: "", crateVersion: "0.0.0" }), "0.0.0");
  });
});

describe("readHostCrateVersion", () => {
  test("reads this repository's goat2-host version", () => {
    assert.match(readHostCrateVersion(REPO_ROOT), /^\d+\.\d+\.\d+/);
  });
  test("ignores versions outside [package]", () => {
    const root = fakeRepo("deps", '[package]\nname = "goat2-host"\nversion = "1.2.3"\n\n[dependencies.x]\nversion = "9.9.9"\n');
    assert.equal(readHostCrateVersion(root), "1.2.3");
  });
  test("refuses an inherited version it cannot resolve", () => {
    const root = fakeRepo("inherit", '[package]\nname = "goat2-host"\nversion.workspace = true\n');
    assert.throws(() => readHostCrateVersion(root), /no literal \[package\] version/);
  });
});

describe("parseHostVersionOutput", () => {
  test("reads the version field", () => {
    assert.equal(parseHostVersionOutput('{"version":"0.0.0+0123456789ab"}\n'), "0.0.0+0123456789ab");
  });
  test("refuses non-JSON and a missing version", () => {
    assert.throws(() => parseHostVersionOutput("goat2-host 1.0"), /no JSON/);
    assert.throws(() => parseHostVersionOutput('{"version":""}'), /no version/);
    assert.throws(() => parseHostVersionOutput("null"), /no version/);
  });
});

describe("resolveHostVersion", () => {
  const dev = { buildVersion: "", buildCommit: SHA, crateVersion: "0.0.0" };
  test("exec accepts the version the binary reports when it matches", () => {
    assert.equal(resolveHostVersion("host", dev, "exec", () => "0.0.0+0123456789ab"), "0.0.0+0123456789ab");
  });
  test("exec refuses a binary built from another commit", () => {
    assert.throws(() => resolveHostVersion("host", dev, "exec", () => "0.0.0+ffffffffffff"), /reports version 0\.0\.0\+ffffffffffff/);
  });
  test("scan finds the release tag in a cross-compiled binary", () => {
    const bin = fakeBinary("release-host", `\u0000ELF...goat2-v2.1.0...${SHA}\u0000`);
    const release = { buildVersion: "goat2-v2.1.0", buildCommit: SHA, crateVersion: "0.0.0" };
    assert.equal(resolveHostVersion(bin, release, "scan"), "goat2-v2.1.0");
  });
  test("scan refuses a binary without the release tag even when it holds the commit", () => {
    const bin = fakeBinary("dev-host", `\u0000ELF...${SHA}\u0000`);
    const release = { buildVersion: "goat2-v2.1.0", buildCommit: SHA, crateVersion: "0.0.0" };
    assert.throws(() => resolveHostVersion(bin, release, "scan"), /does not contain the build stamp goat2-v2\.1\.0/);
  });
  test("scan of an unstamped dev binary needs the full commit", () => {
    const bin = fakeBinary("other-host", "\u0000ELF...0123456789ab\u0000");
    assert.throws(() => resolveHostVersion(bin, dev, "scan"), /does not contain the build stamp/);
  });
  test("scan runs a binary built for this machine, whose short stamp may not be in one piece", () => {
    // x64 code for a 12-byte string: movabsq $"goat2-v2", then movl $".1.0".
    const elf = Buffer.alloc(64);
    elf.writeUInt32BE(0x7f454c46, 0);
    elf.writeUInt16LE(62, 18);
    const bin = join(scratch, "native-host");
    writeFileSync(bin, Buffer.concat([elf, Buffer.from("goat2-v2\u0000\u0000.1.0")]));
    const release = { buildVersion: "goat2-v2.1.0", buildCommit: SHA, crateVersion: "0.0.0" };
    const here = { platform: "linux", arch: "x64" };
    assert.equal(resolveHostVersion(bin, release, "scan", () => "goat2-v2.1.0", here), "goat2-v2.1.0");
    assert.throws(() => resolveHostVersion(bin, release, "scan", () => "goat2-v2.0.9", here), /reports version goat2-v2\.0\.9/);
    // On another machine it cannot run, so the bytes still decide.
    const never = () => assert.fail("ran a foreign binary");
    assert.throws(() => resolveHostVersion(bin, release, "scan", never, { platform: "linux", arch: "arm64" }), /does not contain the build stamp/);
    assert.throws(() => resolveHostVersion(bin, release, "scan", never, { platform: "win32", arch: "x64" }), /does not contain the build stamp/);
  });
  test("reads the target of ELF, PE and Mach-O headers", () => {
    const pe = Buffer.alloc(256);
    pe.write("MZ", 0, "latin1");
    pe.writeUInt32LE(128, 60);
    pe.writeUInt32BE(0x50450000, 128);
    pe.writeUInt16LE(0x8664, 132);
    assert.deepEqual(executableTarget(pe), { platform: "win32", arch: "x64" });
    pe.writeUInt16LE(0xaa64, 132);
    assert.deepEqual(executableTarget(pe), { platform: "win32", arch: "arm64" });
    pe.writeUInt32LE(1000, 60);
    assert.equal(executableTarget(pe), null);
    assert.equal(executableTarget(Buffer.from("#!/bin/sh\n")), null);
    const self = executableTarget(readFileSync(process.execPath));
    if (self !== null) assert.deepEqual(self, { platform: process.platform, arch: process.arch });
  });
  test("exec runs a real program and scrubs the host identity", { skip: process.platform === "win32" ? "POSIX shell fake host" : false }, () => {
    const bin = fakeBinary(
      "fake-goat2-host",
      '#!/bin/sh\n[ "$1" = version ] || exit 3\n[ -z "$GOAT2_DATA_DIR" ] || exit 4\nprintf \'{"version":"0.0.0+0123456789ab"}\\n\'\n',
    );
    chmodSync(bin, 0o755);
    const saved = process.env.GOAT2_DATA_DIR;
    process.env.GOAT2_DATA_DIR = join(scratch, "live-data-dir");
    try {
      assert.equal(runHostVersion(bin), "0.0.0+0123456789ab");
    } finally {
      if (saved === undefined) delete process.env.GOAT2_DATA_DIR;
      else process.env.GOAT2_DATA_DIR = saved;
    }
  });
});

describe("build-info.json", () => {
  const base: BuildInfo = {
    commit: SHA.slice(0, 12),
    sha: SHA,
    branch: "goat2",
    dirty: false,
    builtAt: "2026-12-09T00:00:00Z",
    inspect: false,
    channel: "nightly",
    hostVersion: "goat2-v2.1.0",
  };
  test("keeps every field main.ts reads and stamps the host compatibility contract", () => {
    const parsed = JSON.parse(serializeBuildInfo(base)) as Record<string, unknown>;
    assert.deepEqual(Object.keys(parsed), ["commit", "sha", "branch", "dirty", "builtAt", "inspect", "channel", "hostVersion", "desktopHostCompatibility"]);
    assert.ok(typeof parsed.desktopHostCompatibility === "string" && parsed.desktopHostCompatibility.length > 0);
    assert.deepEqual(parsed, { ...base, desktopHostCompatibility: parsed.desktopHostCompatibility });
  });
  test("refuses a short sha, a mismatched commit, an unknown channel and an empty hostVersion", () => {
    assert.throws(() => serializeBuildInfo({ ...base, sha: "abc" }), /40 lowercase hex/);
    assert.throws(() => serializeBuildInfo({ ...base, commit: "ffffffffffff" }), /first 12 characters/);
    assert.throws(() => serializeBuildInfo({ ...base, channel: "beta" }), /dev, nightly or stable/);
    assert.throws(() => serializeBuildInfo({ ...base, hostVersion: "" }), /hostVersion is empty/);
  });
  test("the CLI arguments accept an empty --build-version and refuse unknown flags", () => {
    const argv = [
      "--out", join(scratch, "a.json"), "--sha", SHA, "--branch", "goat2", "--dirty", "true",
      "--built-at", "2026-12-09T00:00:00Z", "--inspect", "false", "--channel", "dev",
      "--host-binary", "host", "--build-version", "",
    ];
    const args = parseWriteBuildInfoArgs(argv, REPO_ROOT);
    assert.equal(args.buildVersion, "");
    assert.equal(args.verify, "exec");
    assert.equal(args.dirty, true);
    assert.throws(() => parseWriteBuildInfoArgs([...argv, "--bogus", "x"], REPO_ROOT), /unknown option --bogus/);
    assert.throws(() => parseWriteBuildInfoArgs(argv.slice(2), REPO_ROOT), /missing --out/);
  });
  test("writes the verified host version end to end", () => {
    const root = fakeRepo("e2e", '[package]\nname = "goat2-host"\nversion = "0.0.0"\n');
    const out = join(scratch, "build-info.json");
    const args = parseWriteBuildInfoArgs(
      [
        "--out", out, "--sha", SHA, "--branch", "goat2", "--dirty", "false", "--built-at", "2026-12-09T00:00:00Z",
        "--inspect", "false", "--channel", "dev", "--host-binary", "host", "--build-version", "", "--repo-root", root,
      ],
      REPO_ROOT,
    );
    writeBuildInfoFromArgs(args, () => "0.0.0+0123456789ab");
    const written = JSON.parse(readFileSync(out, "utf8")) as BuildInfo;
    assert.equal(written.hostVersion, "0.0.0+0123456789ab");
    assert.equal(written.commit, "0123456789ab");
    assert.equal(written.channel, "dev");
  });
});

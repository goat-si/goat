// scripts/release/build-pen-rust.sh (Pen Rust Phase 4a-2): the one way a release builds goat2-pen-rust. A stub cargo
// stands in for the build: the script must pass GOAT2_PEN_VERSION, build in a cargo invocation of its own, refuse a binary
// that does not say `pen <version>` (an unstamped build says `pen dev`) and refuse bad arguments.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

const SCRIPT = new URL("./build-pen-rust.sh", import.meta.url);

function workspace(t: { after(fn: () => void): void }, stubVersion?: string) {
  const dir = mkdtempSync(join(tmpdir(), "goat2-build-pen-rust-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  mkdirSync(join(dir, "scripts", "release"), { recursive: true });
  copyFileSync(SCRIPT, join(dir, "scripts", "release", "build-pen-rust.sh"));
  copyFileSync(new URL("./unwind-flags.sh", import.meta.url), join(dir, "scripts", "release", "unwind-flags.sh"));
  mkdirSync(join(dir, "crates", "goat2-pen-cli"), { recursive: true });
  writeFileSync(join(dir, "crates", "goat2-pen-cli", "Cargo.toml"), "");
  const stubs = join(dir, "stubs");
  mkdirSync(stubs);
  // cargo: log the arguments and the version it got, write target/release/goat2-pen-rust printing a version.
  const said = stubVersion === undefined ? '"pen $GOAT2_PEN_VERSION"' : JSON.stringify("pen " + stubVersion);
  writeFileSync(join(stubs, "cargo"), [
    "#!/bin/sh",
    'printf "%s|%s\\n" "$*" "$GOAT2_PEN_VERSION" >> "$CARGO_LOG"',
    "mkdir -p target/release",
    "printf '#!/bin/sh\\necho %s\\n' " + said + " > target/release/goat2-pen-rust",
    "chmod 755 target/release/goat2-pen-rust",
    "",
  ].join("\n"));
  chmodSync(join(stubs, "cargo"), 0o755);
  const run = (...args: string[]) => spawnSync("bash", ["scripts/release/build-pen-rust.sh", ...args], {
    cwd: dir, encoding: "utf8", env: { PATH: stubs + ":/usr/bin:/bin", HOME: dir, CARGO_LOG: join(dir, "cargo.log") },
  });
  return { dir, run, log: () => (existsSync(join(dir, "cargo.log")) ? readFileSync(join(dir, "cargo.log"), "utf8") : "") };
}

describe("build-pen-rust.sh", () => {
  it("builds goat2-pen-rust alone with the release version stamped and copies it to --out", (t) => {
    const w = workspace(t);
    const r = w.run("--target", "host", "--version", "1.2.3-nightly.20261219.4", "--out", "out/goat2-pen-rust");
    assert.equal(r.status, 0, r.stdout + r.stderr);
    assert.equal(w.log(), "build --release --locked -p goat2-pen-cli --bin goat2-pen-rust|1.2.3-nightly.20261219.4\n");
    assert.equal(readFileSync(join(w.dir, "out", "goat2-pen-rust"), "utf8"), readFileSync(join(w.dir, "target", "release", "goat2-pen-rust"), "utf8"));
    assert.match(r.stdout, /built .*out\/goat2-pen-rust \(host, pen 1\.2\.3-nightly\.20261219\.4, release channel, \d+ bytes, version checked\)/u);
  });

  it("refuses a binary that does not say pen <version> (an unstamped build says pen dev)", (t) => {
    const w = workspace(t, "dev");
    const r = w.run("--target", "host", "--version", "1.2.3", "--out", "out/goat2-pen-rust");
    assert.equal(r.status, 1);
    assert.match(r.stderr, /version printed 'pen dev', expected 'pen 1\.2\.3'/u);
  });

  it("passes the cross-build frontends and their targets, and refuses bad arguments before building", (t) => {
    const w = workspace(t);
    for (const [args, want] of [
      [["--target", "x", "--version", "1", "--out", "o"], /--target must be host or a release target triple/u],
      [["--target", "host", "--version", "1 2", "--out", "o"], /--version must be a semver/u],
      [["--target", "host", "--version", "1.0.0"], /--out is required/u],
      [["--target", "host", "--builder", "zigbuild", "--version", "1", "--out", "o"], /--target host builds with cargo only/u],
      [["--target", "x86_64-pc-windows-msvc", "--builder", "zigbuild", "--version", "1", "--out", "o"], /zigbuild is for the Linux targets/u],
      [["--target", "aarch64-unknown-linux-gnu", "--builder", "xwin", "--version", "1", "--out", "o"], /xwin is for the Windows targets/u],
      [["--target", "host", "--version", "1", "--out", "o", "--frob"], /unknown option --frob/u],
    ] as const) {
      const r = w.run(...args);
      assert.equal(r.status, 2, args.join(" ") + ": " + r.stderr);
      assert.match(r.stderr, want);
    }
    assert.equal(w.log(), "", "nothing was built for a refused call");
  });
});

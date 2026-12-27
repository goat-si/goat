// The size ratchet of the shipped host binaries (host-size.ts, host-size-budget.json, docs/RELEASE.md "Host binary size").
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import { type SizeBudget, checkSizes, machoEhFrameSize, parseBudget, ratchetSizes, sizeWaivers, tightenSizes } from "./host-size.ts";

const ROOT = NodePath.join(import.meta.dirname, "../..");
const read = (path: string) => NodeFS.readFileSync(NodePath.join(ROOT, path), "utf8");
const BUDGET = "scripts/release/host-size-budget.json";
const budget = (hostX64: number, cliX64 = 100): SizeBudget => ({ "linux-x64": { "goat2-host": hostX64, goat2: cliX64 } });

function inTempDir<T>(run: (dir: string) => T): T {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-host-size-"));
  try {
    return run(dir);
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
}

NodeTest.test("a binary at its ceiling passes, one byte more or a missing binary fails", () => {
  NodeAssert.deepEqual(checkSizes(budget(1000), "linux-x64", { "goat2-host": 1000, goat2: 100 }).problems, []);
  NodeAssert.match(checkSizes(budget(1000), "linux-x64", { "goat2-host": 1001, goat2: 100 }).problems.join(), /linux-x64\/goat2-host is 1,001 bytes, 1 over its ceiling of 1,000/);
  NodeAssert.match(checkSizes(budget(1000), "linux-x64", { goat2: 100 }).problems.join(), /goat2-host was not built/);
  NodeAssert.throws(() => checkSizes(budget(1000), "linux-riscv", {}), /no ceilings for linux-riscv/);
});

NodeTest.test("ceilings only go down without a waiver that names them", () => {
  NodeAssert.deepEqual(ratchetSizes(null, budget(1000), new Set()), []);
  NodeAssert.deepEqual(ratchetSizes(budget(1000), budget(900), new Set()), []);
  NodeAssert.match(ratchetSizes(budget(1000), budget(1001), new Set()).join(), /linux-x64\/goat2-host: ceiling raised from 1,000 to 1,001/);
  NodeAssert.match(ratchetSizes(budget(1000), {}, new Set()).join(), /linux-x64\/goat2-host: ceiling removed.*linux-x64\/goat2: ceiling removed/);
  const waived = sizeWaivers(["feat: x\n\nHost-Size-Raise: linux-x64/goat2-host: the new parser\nHost-Size-Raise: linux-x64/goat2:"]);
  NodeAssert.deepEqual([...waived], ["linux-x64/goat2-host"], "a waiver needs a reason");
  NodeAssert.deepEqual(ratchetSizes(budget(1000), budget(2000), waived), []);
  NodeAssert.equal(ratchetSizes(budget(1000, 100), budget(2000, 200), waived).length, 1);
});

NodeTest.test("tightening lowers a ceiling to the size plus 3% and never raises one", () => {
  NodeAssert.deepEqual(tightenSizes(budget(1_000_000, 100), "linux-x64", { "goat2-host": 500_000, goat2: 99 }), {
    "linux-x64": { "goat2-host": 515_000, goat2: 100 },
  });
});

NodeTest.test("the committed budget covers every release target", () => {
  const committed = parseBudget(read(BUDGET));
  NodeAssert.deepEqual(Object.keys(committed).sort(), ["linux-arm64", "linux-x64", "macos-arm64", "win-arm64", "win-x64"]);
  for (const [target, sizes] of Object.entries(committed)) {
    NodeAssert.deepEqual(Object.keys(sizes).sort(), target === "macos-arm64" ? ["goat2", "goat2-host", "goat2-host-eh-frame", "goat2-host-fat"] : ["goat2", "goat2-host"]);
  }
  for (const bad of ["[]", '{"linux-x64":{"goat2-host":"1"}}', '{"linux-x64":{"goat2-host":0}}']) NodeAssert.throws(() => parseBudget(bad), /host-size-budget/);
});

NodeTest.test("check reads .exe names, fails over a ceiling, and only reports with --report-only", () => {
  inTempDir((dir) => {
    const write = (name: string, size: number) => NodeFS.truncateSync(NodePath.join(dir, name), (NodeFS.writeFileSync(NodePath.join(dir, name), ""), size));
    const check = (...args: string[]) =>
      NodeChild.spawnSync(process.execPath, [NodePath.join(import.meta.dirname, "host-size.ts"), "check", "--bin-dir", dir, ...args], { encoding: "utf8" });
    write("goat2-host.exe", 1024);
    write("goat2.exe", 1024);
    NodeAssert.equal(check("--target", "win-x64").status, 0);
    write("goat2.exe", 2 ** 31);
    const over = check("--target", "win-x64");
    NodeAssert.equal(over.status, 1);
    NodeAssert.match(over.stdout, /^::error::win-x64\/goat2 is 2,147,483,648 bytes/m);
    const reported = check("--target", "win-x64", "--report-only");
    NodeAssert.equal(reported.status, 0);
    NodeAssert.match(reported.stdout, /^::warning::win-x64\/goat2 is /m);
    NodeAssert.equal(check("--target", "win-x64", "--unknown").status, 2);
  });
});

NodeTest.test("diff compares two commits and reads waivers from commits and the pull request text", { skip: process.platform === "win32" ? "git identity on POSIX" : false }, () => {
  inTempDir((dir) => {
    const git = (...args: string[]) => NodeChild.execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", ...args], { cwd: dir, encoding: "utf8" });
    const commit = (size: number, message: string) => {
      NodeFS.mkdirSync(NodePath.join(dir, "scripts/release"), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(dir, BUDGET), JSON.stringify(budget(size)));
      git("add", "-A");
      git("commit", "-q", "-m", message);
    };
    const diff = (body = "", base = "HEAD^1") =>
      NodeChild.spawnSync(process.execPath, [NodePath.join(import.meta.dirname, "host-size.ts"), "diff", "--base", base, "--head", "HEAD"], {
        cwd: dir, encoding: "utf8", env: { ...process.env, HOST_SIZE_PR_BODY: body },
      }).status;
    git("init", "-q");
    commit(1000, "base");
    commit(1100, "raise");
    NodeAssert.equal(diff(), 1);
    NodeAssert.equal(diff("Host-Size-Raise: linux-x64/goat2-host: a reason"), 0);
    commit(1200, "raise\n\nHost-Size-Raise: linux-x64/goat2-host: a reason");
    NodeAssert.equal(diff(), 0);
    NodeAssert.equal(diff("", "no-such-commit"), 1, "an unknown base must not read as a new file");
  });
});

NodeTest.test("every release leg checks its host, nightly strictly, and older commits without the script are left alone", () => {
  const steps = (path: string) => [...read(path).matchAll(/\n      - name: Check the host binary sizes\n((?:        .*\n)+)/g)].map((match) => match[1] as string);
  const release = steps(".github/workflows/goat2-release.yml");
  const windows = steps(".github/workflows/goat2-windows-release.yml");
  NodeAssert.equal(release.length, 2, "macOS, and the Linux and Windows legs");
  NodeAssert.equal(windows.length, 1);
  NodeAssert.equal(windows[0], release[1], "both workflows build the Windows legs with the same steps");
  for (const step of [...release, ...windows]) {
    NodeAssert.match(step, /\n?        if: hashFiles\('scripts\/release\/host-size\.ts'\) != ''\n/);
    NodeAssert.match(step, /\[ "\$CHANNEL" = nightly \] \|\| args\+=\(--report-only\)\n/);
  }
  NodeAssert.match(read(".github/workflows/ci.yml"), /node scripts\/release\/host-size\.ts diff --base /);
});

NodeTest.test("the shipped binaries are built for size except the listed CPU-heavy crates, and the phone library keeps its own settings", () => {
  const sections = read("Cargo.toml").split(/\n(?=\[)/).map((part) => part.replace(/^#.*\n?/gm, "").trim().split("\n").filter((line) => line !== ""));
  const section = (name: string) => sections.find(([head]) => head === "[" + name + "]")?.slice(1);
  NodeAssert.deepEqual(section("profile.release"), ['opt-level = "s"', 'lto = "thin"', 'strip = "symbols"'], "panic stays at its default, unwind");
  const prefix = "[profile.release.package.";
  const packages = sections.filter(([head]) => head?.startsWith(prefix)).map(([head, ...keys]) => [head?.slice(prefix.length, -1), keys]);
  NodeAssert.deepEqual(Object.fromEntries(packages), {
    "goat2-host": ['opt-level = "s"', 'strip = "symbols"', "codegen-units = 1"],
    "goat2-host-mcp-dispatch": ['opt-level = "s"', "codegen-units = 1"],
    "goat2-host-cli": ["opt-level = 3", "codegen-units = 1"],
  });

  const fast = (section("profile.release.package") ?? []).map((line) => {
    const name = /^([a-z0-9_-]+) = \{ opt-level = 3 \}$/.exec(line)?.[1];
    NodeAssert.ok(name, "not a plain opt-level 3 line: " + line);
    return name;
  });
  for (const name of ["goat2-host-search", "goat2-memory", "goat2-repo-map", "goat2-thread-store", "tree-sitter", "tokenizers", "libsqlite3-sys", "ring", "zstd-sys", "image", "rquickjs-sys"]) {
    NodeAssert.ok(fast.includes(name), name + " keeps opt-level 3");
  }
  const lock = read("Cargo.lock");
  for (const name of fast) NodeAssert.ok(lock.includes('\nname = "' + name + '"\n'), name + " is not in Cargo.lock");

  NodeAssert.deepEqual(section("profile.release-mobile"), ['inherits = "release"', 'opt-level = "s"', "codegen-units = 1", 'panic = "unwind"', 'strip = "none"']);
  NodeAssert.deepEqual(section("profile.release-mobile.package"), fast.map((name) => name + ' = { opt-level = "s", strip = "none" }'));
  NodeAssert.doesNotMatch((section("profile.dev") ?? []).join("\n"), /opt-level/);
});

const MACOS_FLAGS = "-Cforce-unwind-tables=no -Cllvm-args=--emit-compact-unwind-non-canonical";
const LINUX_ARM64_FLAGS = "-Cforce-unwind-tables=no";
const LINUX_ON = { GOAT2_UNWIND_LINUX_ARM64: "on" };
const posixOnly = { skip: process.platform === "win32" ? "bash scripts" : false };
/** Runs a bash script that has sourced unwind-flags.sh, with only the given variables. */
const unwind = (script: string, env: Record<string, string> = {}) =>
  NodeChild.spawnSync("bash", ["-euc", '. "$0"; ' + script, NodePath.join(ROOT, "scripts/release/unwind-flags.sh")], {
    encoding: "utf8", env: { PATH: "/usr/bin:/bin", ...env },
  });

NodeTest.test("macOS arm64 gets unwind flags, Linux arm64 only when switched on, and each has its own switch", posixOnly, () => {
  const flags = (target: string, env?: Record<string, string>) => unwind('unwind_flags_for "' + target + '"', env).stdout;
  NodeAssert.equal(flags("aarch64-apple-darwin"), MACOS_FLAGS);
  NodeAssert.equal(flags("aarch64-unknown-linux-gnu"), "", "off until its crash output is tested");
  NodeAssert.equal(flags("aarch64-unknown-linux-gnu", LINUX_ON), LINUX_ARM64_FLAGS);
  for (const target of ["", "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc", "aarch64-apple-ios", "aarch64-apple-ios-sim", "aarch64-linux-android"]) {
    NodeAssert.equal(flags(target, LINUX_ON), "", target);
  }
  NodeAssert.equal(flags("aarch64-apple-darwin", { GOAT2_UNWIND_MACOS_ARM64: "off" }), "");
  NodeAssert.equal(flags("aarch64-unknown-linux-gnu", { ...LINUX_ON, GOAT2_UNWIND_MACOS_ARM64: "off" }), LINUX_ARM64_FLAGS);
});

NodeTest.test("unwind flags are added to RUSTFLAGS once, and refused where they do not belong", posixOnly, () => {
  const add = (target: string, env: Record<string, string> = {}) => unwind('add_unwind_flags "' + target + '"; printf %s "${RUSTFLAGS-unset}"', env);
  NodeAssert.equal(add("aarch64-apple-darwin", { RUSTFLAGS: "--remap-path-prefix=/a=b" }).stdout, "--remap-path-prefix=/a=b " + MACOS_FLAGS);
  NodeAssert.equal(add("aarch64-apple-darwin", { RUSTFLAGS: MACOS_FLAGS }).stdout, MACOS_FLAGS);
  NodeAssert.equal(add("aarch64-apple-darwin").stdout, MACOS_FLAGS);
  NodeAssert.equal(add("x86_64-unknown-linux-gnu").stdout, "unset");
  NodeAssert.equal(add("x86_64-pc-windows-msvc", { RUSTFLAGS: "-C target-feature=+crt-static" }).stdout, "-C target-feature=+crt-static");
  for (const [target, held] of [["x86_64-unknown-linux-gnu", LINUX_ARM64_FLAGS], ["aarch64-unknown-linux-gnu", MACOS_FLAGS], ["x86_64-pc-windows-msvc", LINUX_ARM64_FLAGS]] as const) {
    const refused = add(target, { RUSTFLAGS: held });
    NodeAssert.equal(refused.status, 1, target);
    NodeAssert.match(refused.stderr, /must not get/);
  }
});

NodeTest.test("the Linux and Windows release legs take their flags from RUST_TARGET through rust-path-remap.sh", posixOnly, () => {
  inTempDir((dir) => {
    const remapped = (target: string) => {
      const file = NodePath.join(dir, "env");
      NodeFS.writeFileSync(file, "");
      const run = NodeChild.spawnSync("bash", [NodePath.join(ROOT, "scripts/release/rust-path-remap.sh")], {
        encoding: "utf8", env: { PATH: "/usr/bin:/bin", HOME: "/h", GITHUB_WORKSPACE: "/w", GITHUB_ENV: file, RUST_TARGET: target, ...LINUX_ON },
      });
      NodeAssert.equal(run.status, 0, run.stderr);
      return /^RUSTFLAGS=(.*)$/m.exec(NodeFS.readFileSync(file, "utf8"))?.[1] ?? "";
    };
    const paths = "--remap-path-prefix=/h=~ --remap-path-prefix=/h/.cargo=/cargo --remap-path-prefix=/w=/goat2-build";
    NodeAssert.equal(remapped("aarch64-unknown-linux-gnu"), paths + " " + LINUX_ARM64_FLAGS);
    for (const target of ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"]) NodeAssert.equal(remapped(target), paths, target);
  });
});

NodeTest.test("no other build file names an unwind flag, and the Dev app keeps the compiler's defaults", () => {
  const files = NodeChild.execFileSync("git", ["grep", "-lE", "force-unwind-tables|emit-compact-unwind|use-sync-unwind", "--", ":!docs", ":!*.md"], { cwd: ROOT, encoding: "utf8" });
  NodeAssert.deepEqual(files.trim().split("\n").filter((file) => file !== "scripts/release/host-size.test.ts"), ["scripts/release/unwind-flags.sh"]);
  NodeAssert.match(read("scripts/build-dev-app.sh"), /\nif \[\[ "\$CHANNEL" != "dev" \]\]; then\n  source "\$REPO\/scripts\/release\/unwind-flags\.sh"\n  add_unwind_flags "\$\(unwind_host_target\)"\nfi\nGOAT2_BUILD_VERSION=/);
});

/** A Mach-O header with one __TEXT segment that has a __text and an __eh_frame section. */
function machO(ehFrame: number): Buffer {
  const file = Buffer.alloc(32 + 72 + 2 * 80);
  file.writeUInt32LE(0xfeedfacf, 0);
  file.writeUInt32LE(1, 16);
  file.writeUInt32LE(72 + 2 * 80, 20);
  file.writeUInt32LE(0x19, 32);
  file.writeUInt32LE(72 + 2 * 80, 36);
  file.writeUInt32LE(2, 32 + 64);
  for (const [i, [name, size]] of ([["__text", 7], ["__eh_frame", ehFrame]] as const).entries()) {
    file.write(name, 104 + 80 * i, "latin1");
    file.write("__TEXT", 120 + 80 * i, "latin1");
    file.writeBigUInt64LE(BigInt(size), 144 + 80 * i);
  }
  return file;
}

NodeTest.test("a fat host and an announced thin fallback have a ceiling each, and only the size of the right one counts", () => {
  inTempDir((dir) => {
    // A copy of the script beside a small budget, because it reads the budget from its own folder.
    const script = NodePath.join(dir, "host-size.ts");
    NodeFS.copyFileSync(NodePath.join(import.meta.dirname, "host-size.ts"), script);
    const budgetFile = NodePath.join(dir, "host-size-budget.json");
    const ceilings = { "macos-arm64": { "goat2-host": 10_000, goat2: 10_000, "goat2-host-fat": 2_000 } };
    const check = (form: string | null, size: number, ...args: string[]) => {
      NodeFS.writeFileSync(budgetFile, JSON.stringify(ceilings));
      NodeFS.writeFileSync(NodePath.join(dir, "goat2"), Buffer.alloc(100));
      NodeFS.writeFileSync(NodePath.join(dir, "goat2-host"), Buffer.alloc(size));
      NodeFS.rmSync(NodePath.join(dir, "goat2-host.form"), { force: true });
      if (form !== null) NodeFS.writeFileSync(NodePath.join(dir, "goat2-host.form"), form);
      const ran = NodeChild.spawnSync(process.execPath, [script, "check", "--target", "macos-arm64", "--bin-dir", dir, ...args], { encoding: "utf8" });
      return { status: ran.status, out: ran.stdout + ran.stderr, after: (JSON.parse(NodeFS.readFileSync(budgetFile, "utf8")) as typeof ceilings)["macos-arm64"] };
    };
    const fat = check("fat 2000\n", 2000);
    NodeAssert.equal(fat.status, 0, fat.out);
    NodeAssert.match(fat.out, /^macos-arm64\/goat2-host was built with fat LTO$/m);
    const tooBig = check("fat 2001\n", 2001);
    NodeAssert.equal(tooBig.status, 1);
    NodeAssert.match(tooBig.out, /^::error::macos-arm64\/goat2-host-fat is 2,001 bytes, 1 over its ceiling of 2,000/m);
    const fallback = check("thin-fallback 9000\n", 9000);
    NodeAssert.equal(fallback.status, 0, fallback.out);
    NodeAssert.match(fallback.out, /^macos-arm64\/goat2-host was built with thin LTO, the announced fallback/m);
    NodeAssert.doesNotMatch(fallback.out, /goat2-host-fat/);
    NodeAssert.match(check("thin-fallback 10001\n", 10_001).out, /^::error::macos-arm64\/goat2-host is 10,001 bytes/m);
    NodeAssert.equal(check(null, 9000).status, 0, "fat LTO switched off, or a commit before it");
    for (const wrong of ["fat 1999\n", "fat\n", "slim 2000\n"]) NodeAssert.equal(check(wrong, 2000).status, 2, "a form file that does not describe this binary: " + wrong);
    NodeAssert.deepEqual(check("fat 1000\n", 1000, "--tighten").after, { "goat2-host": 10_000, goat2: 103, "goat2-host-fat": 1_030 }, "the thin ceiling stays");
    NodeAssert.deepEqual(check(null, 1000, "--tighten", "--form", "fat").after["goat2-host"], 10_000);
    NodeAssert.deepEqual(check("thin-fallback 9000\n", 9000, "--tighten").after, { "goat2-host": 9_270, goat2: 103, "goat2-host-fat": 2_000 });
    const unnamed = check(null, 1000, "--tighten");
    NodeAssert.equal(unnamed.status, 2);
    NodeAssert.deepEqual(unnamed.after, ceilings["macos-arm64"]);
    NodeAssert.equal(check(null, 1000, "--form", "slim").status, 2);
  });
});

NodeTest.test("a macOS host whose __eh_frame grew back fails the size check", () => {
  inTempDir((dir) => {
    const ceiling = parseBudget(read(BUDGET))["macos-arm64"]?.["goat2-host-eh-frame"] as number;
    const check = (ehFrame: number) => {
      for (const name of ["goat2", "goat2-host"]) NodeFS.writeFileSync(NodePath.join(dir, name), machO(ehFrame));
      return NodeChild.spawnSync(process.execPath, [NodePath.join(import.meta.dirname, "host-size.ts"), "check", "--target", "macos-arm64", "--bin-dir", dir], { encoding: "utf8" });
    };
    NodeAssert.equal(check(ceiling).status, 0);
    const over = check(ceiling + 1);
    NodeAssert.equal(over.status, 1);
    NodeAssert.match(over.stdout, /^::error::macos-arm64\/goat2-host-eh-frame is /m);
    NodeAssert.ok(ceiling < 30_000_000, "the default build has over 30 MB");
    const file = NodePath.join(dir, "elf");
    NodeFS.writeFileSync(file, Buffer.alloc(64));
    NodeAssert.throws(() => machoEhFrameSize(file), /not a thin 64-bit Mach-O/);
  });
});

// The size ratchet of the shipped host binaries (host-size.ts, host-size-budget.json, docs/RELEASE.md "Host binary size").
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import { type SizeBudget, checkSizes, parseBudget, ratchetSizes, sizeWaivers, tightenSizes } from "./host-size.ts";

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
  for (const sizes of Object.values(committed)) NodeAssert.deepEqual(Object.keys(sizes).sort(), ["goat2", "goat2-host"]);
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

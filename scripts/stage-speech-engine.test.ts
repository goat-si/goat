// Tests for scripts/stage-speech-engine.sh: the size ceiling for the staged native speech engine. Runs the real script
// from a fake repository whose @transcribe-cpp/linux-x64-cpu-vulkan package is sized like the pinned 0.4.1 release
// (66,597,314 bytes unpacked, 63.5 MiB), with uname faked to Linux x86_64, so it needs neither the package nor Linux.
//   node --test scripts/stage-speech-engine.test.ts
import assert from "node:assert/strict";
import * as cp from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { after, test } from "node:test";

const SCRIPT = path.join(import.meta.dirname, "stage-speech-engine.sh");
const LINUX_X64_ENGINE_BYTES = 66_597_314;
const MIB = 1024 * 1024;
const work = fs.mkdtempSync(path.join(os.tmpdir(), "stage-speech-engine-test-"));
after(() => fs.rmSync(work, { recursive: true, force: true }));

/** A fake repository holding the script and a linux-x64 engine package whose staged files total `bytes`. */
function fakeRepo(name: string, bytes: number): string {
  const repo = path.join(work, name);
  fs.mkdirSync(path.join(repo, "scripts"), { recursive: true });
  fs.copyFileSync(SCRIPT, path.join(repo, "scripts", "stage-speech-engine.sh"));
  fs.mkdirSync(path.join(repo, "apps", "desktop"), { recursive: true });
  fs.writeFileSync(path.join(repo, "apps", "desktop", "package.json"), '{"name":"fake-desktop"}\n');
  const pkg = path.join(repo, "apps", "desktop", "node_modules", "@transcribe-cpp", "linux-x64-cpu-vulkan");
  fs.mkdirSync(path.join(pkg, "licenses"), { recursive: true });
  fs.writeFileSync(path.join(pkg, "package.json"), '{"name":"@transcribe-cpp/linux-x64-cpu-vulkan","version":"0.4.1"}\n');
  const contract = JSON.stringify({ version: "0.4.1", header_hash: "f99ad4169374b8f3" }) + "\n";
  const license = "fake license\n";
  fs.writeFileSync(path.join(pkg, "contract.json"), contract);
  fs.writeFileSync(path.join(pkg, "licenses", "LICENSE"), license);
  const lib = path.join(pkg, "libtranscribe.so");
  fs.writeFileSync(lib, "");
  fs.truncateSync(lib, bytes - Buffer.byteLength(contract) - Buffer.byteLength(license));
  const fakes = path.join(repo, "fakes");
  fs.mkdirSync(fakes);
  fs.writeFileSync(path.join(fakes, "uname"), '#!/usr/bin/env bash\ncase "${1:-}" in -m) echo x86_64 ;; *) echo Linux ;; esac\n', {
    mode: 0o755,
  });
  return repo;
}

/** Stages the fake repository's engine with the given environment; returns the exit code and output. */
function stage(repo: string, env: Record<string, string> = {}): { code: number; output: string } {
  const result = cp.spawnSync("bash", [path.join(repo, "scripts", "stage-speech-engine.sh"), path.join(repo, "out")], {
    encoding: "utf8",
    env: { PATH: `${path.join(repo, "fakes")}${path.delimiter}${process.env.PATH}`, HOME: work, ...env },
  });
  return { code: result.status ?? -1, output: `${result.stdout}${result.stderr}` };
}

test("stages the linux-x64 Vulkan engine (63.5 MiB) under the default ceiling", () => {
  const { code, output } = stage(fakeRepo("linux-x64", LINUX_X64_ENGINE_BYTES));
  assert.equal(code, 0, output);
  assert.match(output, new RegExp(`speech engine staged: ${LINUX_X64_ENGINE_BYTES} bytes`));
});

test("the former 60 MB ceiling refused the linux-x64 Vulkan engine", () => {
  const { code, output } = stage(fakeRepo("linux-x64-at-60", LINUX_X64_ENGINE_BYTES), { GOAT2_SPEECH_ENGINE_MAX_MB: "60" });
  assert.notEqual(code, 0, output);
  assert.match(output, /speech engine exceeds 60 MB/);
});

test("the default ceiling is 80 MB: exactly 80 MiB stages, one byte more is refused", () => {
  const at = stage(fakeRepo("at-80", 80 * MIB));
  assert.equal(at.code, 0, at.output);
  const over = stage(fakeRepo("over-80", 80 * MIB + 1));
  assert.notEqual(over.code, 0, over.output);
  assert.match(over.output, /speech engine exceeds 80 MB/);
});

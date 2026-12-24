import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmod, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { windowsCliLaunchers } from "./windows-cli-launcher.ts";

// windows-nsis-real.test.ts runs goat2.cmd. Git Bash runs the other one, which any sh can stand in for.
it("the Git Bash launcher starts goat2.exe of its own install with every argument and its exit code", { skip: process.platform === "win32" }, async () => {
  const root = await mkdtemp(join(tmpdir(), "goat2 cli launcher-"));
  try {
    for (const dir of ["cli", "bin"]) await mkdir(join(root, "resources", dir), { recursive: true });
    const text = windowsCliLaunchers().find((launcher) => launcher.rel.endsWith("\\goat2"))?.text as string;
    assert.ok(!text.includes("\r"), "sh reads a carriage return as part of the line");
    const launcher = join(root, "resources", "cli", "goat2");
    await writeFile(launcher, text);
    await writeFile(join(root, "resources", "bin", "goat2.exe"), "#!/bin/sh\nprintf '<%s>' \"$@\"\nexit 7\n");
    for (const file of [launcher, join(root, "resources", "bin", "goat2.exe")]) await chmod(file, 0o755);
    const run = spawnSync("sh", ["-c", "goat2 one 'two  words' 'a\nb' '$HOME & x'"], {
      encoding: "utf8", cwd: "/", env: { PATH: join(root, "resources", "cli") + ":/usr/bin:/bin" },
    });
    assert.deepEqual([run.status, run.stdout], [7, "<one><two  words><a\nb><$HOME & x>"], run.stderr);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

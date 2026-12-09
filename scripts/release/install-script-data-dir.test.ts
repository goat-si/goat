import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

// Windows PowerShell 5.1 quotes a native argument that holds a space as "value" and leaves a trailing backslash as is,
// so goat2-host.exe read -DataDir 'C:\a b\' as C:\a b" (docs/design/windows-landmine-audit.md,
// backslash-quote-ends-span). The installer's head (its parameters and their normalization) runs here under Windows
// PowerShell 5.1 and hands -DataDir to a native receiver the way it calls goat2-host.exe.

const scriptPath = join(import.meta.dirname, "..", "install-goat2-server.ps1");
const windowsPowerShell =
  process.platform === "win32" ? join(process.env["SystemRoot"] ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe") : null;

describe("install-goat2-server.ps1 -DataDir reaches goat2-host.exe intact", () => {
  it("passes one exact argument under Windows PowerShell 5.1", { skip: windowsPowerShell === null ? "Windows only" : false }, async () => {
    const script = await readFile(scriptPath, "utf8");
    const end = script.indexOf("# Windows Defender and other scanners");
    assert.ok(end > 0, "install-goat2-server.ps1 keeps its parameter section first");
    const dir = await mkdtemp(join(tmpdir(), "goat2-ps1-datadir-"));
    try {
      const receiver = join(dir, "argv.cjs");
      const out = join(dir, "argv.json");
      await writeFile(receiver, "require('node:fs').writeFileSync(process.env.GOAT2_ARGV_OUT, JSON.stringify(process.argv.slice(2)));\n");
      const probe = join(dir, "head.ps1");
      const call = "\n& $env:GOAT2_TEST_NODE $env:GOAT2_ARGV_RECEIVER service install --data-dir $DataDir\nexit $LASTEXITCODE\n";
      await writeFile(probe, "\ufeff" + script.slice(0, end) + call, "utf8");
      const cases: ReadonlyArray<readonly [string, string]> = [
        ["C:\\Users\\x\\My Data\\", "C:\\Users\\x\\My Data"],
        ["C:\\Users\\x\\한글 폴더\\", "C:\\Users\\x\\한글 폴더"],
        ["C:\\Users\\x\\My Data", "C:\\Users\\x\\My Data"],
        ["C:\\Users\\x\\Data\\", "C:\\Users\\x\\Data"],
        ["D:\\", "D:\\"],
        ["\\\\?\\C:\\", "\\\\?\\C:\\"],
        ["\\\\server\\share name\\goat\\", "\\\\server\\share name\\goat"],
      ];
      // Only what Windows PowerShell needs and the installer's parameter defaults read; nothing of this host's own.
      // Without PATHEXT PowerShell opens goat2-host.exe like a document and does not wait for it.
      const systemRoot = process.env["SystemRoot"] ?? "C:\\Windows";
      const env = {
        SystemRoot: systemRoot,
        SystemDrive: process.env["SystemDrive"] ?? "C:",
        PATH: join(systemRoot, "System32"),
        PATHEXT: ".COM;.EXE;.BAT;.CMD",
        TEMP: dir,
        TMP: dir,
        USERPROFILE: dir,
        LOCALAPPDATA: join(dir, "local"),
        GOAT2_TEST_NODE: process.execPath,
        GOAT2_ARGV_RECEIVER: receiver,
        GOAT2_ARGV_OUT: out,
      };
      for (const [given, expected] of cases) {
        await rm(out, { force: true });
        const run = spawnSync(windowsPowerShell as string, ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", probe, "-DataDir", given], {
          encoding: "utf8",
          env,
          timeout: 60_000,
        });
        assert.equal(run.status, 0, given + ": " + run.stderr);
        assert.deepEqual(JSON.parse(await readFile(out, "utf8")), ["service", "install", "--data-dir", expected], given);
      }
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});


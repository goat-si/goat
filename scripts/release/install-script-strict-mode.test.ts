import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

// Set-StrictMode reaches a script called from a strict caller (`Set-StrictMode -Version Latest; & .\\install-goat2-server.ps1`),
// and the installer's checks read missing properties on purpose: a host status without `running`, a release feed
// without `tag`. Under StrictMode that read throws "The property 'running' cannot be found" in place of the
// installer's own message (docs/design/windows-landmine-audit.md, strictmode-missing-property). The installer's head
// runs here under Windows PowerShell 5.1, followed by its host status check, from a strict caller.

const scriptPath = join(import.meta.dirname, "..", "install-goat2-server.ps1");
const windowsPowerShell =
  process.platform === "win32" ? join(process.env["SystemRoot"] ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe") : null;

describe("install-goat2-server.ps1 under a StrictMode caller", () => {
  it("keeps its own diagnostic for a host status without running", { skip: windowsPowerShell === null ? "Windows only" : false }, async () => {
    const script = await readFile(scriptPath, "utf8");
    const end = script.indexOf("# Windows Defender and other scanners");
    assert.ok(end > 0, "install-goat2-server.ps1 keeps its parameter section first");
    const check = script.match(/^\s*if \(\(\$hostState\.running -isnot \[bool\]\) -or\r?\n.*\r?\n\s*Fail 'inconsistent host status; service registered but not started'\r?\n\s*\}/m);
    assert.ok(check, "install-goat2-server.ps1 checks the host status JSON");
    const dir = await mkdtemp(join(tmpdir(), "goat2-ps1-strict-"));
    try {
      const head = join(dir, "head.ps1");
      await writeFile(head, "\ufeff" + script.slice(0, end) + "\n$hostCode = 1\n$hostState = '{\"pid\":1}' | ConvertFrom-Json\n" + check[0] + "\n", "utf8");
      const systemRoot = process.env["SystemRoot"] ?? "C:\\Windows";
      const run = spawnSync(
        windowsPowerShell as string,
        ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", `Set-StrictMode -Version Latest; & '${head}'`],
        {
          encoding: "utf8",
          env: { SystemRoot: systemRoot, SystemDrive: process.env["SystemDrive"] ?? "C:", PATH: join(systemRoot, "System32"), TEMP: dir, TMP: dir, USERPROFILE: dir, LOCALAPPDATA: join(dir, "local") },
          timeout: 60_000,
        },
      );
      assert.notEqual(run.status, 0, run.stdout);
      assert.match(run.stderr, /goat2 install: inconsistent host status; service registered but not started/);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});
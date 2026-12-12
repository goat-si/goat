import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { cleanHostTestEnv } from "../../apps/desktop/src/test-fixtures/cleanTestEnv.ts";
import { buildWindowsUninstallCloseScript } from "./windows-nsis-script.ts";

const windowsPowerShell =
  process.platform === "win32"
    ? join(process.env["SystemRoot"] ?? "C:\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe")
    : null;

function runPowerShell(script: string, args: readonly string[]): void {
  const run = spawnSync(
    windowsPowerShell as string,
    ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script, ...args],
    { encoding: "utf8", timeout: 30_000, env: cleanHostTestEnv() },
  );
  assert.equal(run.status, 0, run.stderr || run.stdout);
}

function reg(args: readonly string[]): ReturnType<typeof spawnSync> {
  return spawnSync("reg.exe", [...args], { encoding: "utf8", timeout: 10_000, env: cleanHostTestEnv() });
}

describe("goat2-uninstall-close.ps1", () => {
  it(
    "closes only install-owned processes and removes only a protocol command pointing at the install",
    { skip: windowsPowerShell === null ? "Windows only" : false },
    async () => {
      const dir = await mkdtemp(join(tmpdir(), "goat2-uninstall-close-"));
      const install = join(dir, "Install Root");
      const elsewhere = join(dir, "Elsewhere");
      const hostDir = join(install, "resources", "bin");
      const helper = join(dir, "goat2-uninstall-close.ps1");
      const scheme = `goat2-test-${process.pid}`;
      const children: Array<ReturnType<typeof spawn>> = [];
      const start = (exe: string): void => {
        const child = spawn(exe, ["-n", "20", "127.0.0.1"], {
          detached: true,
          stdio: "ignore",
          env: cleanHostTestEnv(),
        });
        children.push(child);
      };
      try {
        await mkdir(hostDir, { recursive: true });
        await mkdir(elsewhere, { recursive: true });
        const appExe = join(install, "goat2-test-app.exe");
        const hostExe = join(hostDir, "goat2-host.exe");
        const independentExe = join(elsewhere, "goat2-host.exe");
        for (const target of [appExe, hostExe, independentExe]) await copyFile(join(process.env["SystemRoot"] ?? "C:\Windows", "System32", "PING.EXE"), target);
        await writeFile(helper, buildWindowsUninstallCloseScript("goat2-test-app.exe"), "utf8");

        start(appExe);
        start(hostExe);
        start(independentExe);

        // Bounded readiness poll: the scan proof is the child's own start proof, so no fixed sleep races it.
        const scanProof = join(dir, "scan proof");
        const scanDeadline = Date.now() + 10_000;
        while (!existsSync(scanProof) && Date.now() < scanDeadline) {
          runPowerShell(helper, [install, scanProof, "scan", scheme, join(dir, "helper copy.ps1")]);
          if (!existsSync(scanProof)) await delay(100);
        }
        assert.equal(existsSync(scanProof), true, "scan did not see install-owned processes");

        const closeProof = join(dir, "close proof");
        runPowerShell(helper, [install, closeProof, "close", scheme, join(dir, "helper copy.ps1")]);
        assert.equal(existsSync(closeProof), true, "close helper did not prove install-owned processes stopped");

        const paths = spawnSync(windowsPowerShell as string, [
          "-NoLogo", "-NoProfile", "-Command",
          "Get-Process -Name goat2-test-app,goat2-host -ErrorAction SilentlyContinue | ForEach-Object { $_.Path }",
        ], { encoding: "utf8", timeout: 10_000, env: cleanHostTestEnv() }).stdout;
        assert.equal(paths.includes(appExe), false, "install-owned app process survived");
        assert.equal(paths.includes(hostExe), false, "install-owned host process survived");
        assert.equal(paths.includes(independentExe), true, "same-named independent host was closed");

        const commandKey = `HKCU\\Software\\Classes\\${scheme}\\shell\\open\\command`;
        const add = reg(["add", commandKey, "/ve", "/d", `"${appExe}" "%1"`, "/f"]);
        assert.equal(add.status, 0, add.stderr);
        const protocolProof = join(dir, "protocol proof");
        runPowerShell(helper, [install, protocolProof, "protocol", scheme, join(dir, "helper copy.ps1")]);
        assert.notEqual(reg(["query", commandKey]).status, 0, "owned protocol command survived");

        assert.equal(reg(["add", commandKey, "/ve", "/d", `"${join(elsewhere, "goat2-test-app.exe")}" "%1"`, "/f"]).status, 0);
        runPowerShell(helper, [install, protocolProof, "protocol", scheme, join(dir, "helper copy.ps1")]);
        assert.equal(reg(["query", commandKey]).status, 0, "foreign protocol command was removed");
      } finally {
        for (const child of children) {
          try { child.kill(); } catch { /* already closed */ }
        }
        reg(["delete", `HKCU\\Software\\Classes\\${scheme}`, "/f"]);
        await rm(dir, { recursive: true, force: true });
      }
    },
  );
});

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

describe("goat2-uninstall-close.ps1", () => {
  it(
    "closes every program the installer put there and nothing else",
    { skip: windowsPowerShell === null ? "Windows only" : false },
    async () => {
      const dir = await mkdtemp(join(tmpdir(), "goat2-uninstall-close-"));
      const install = join(dir, "Install Root");
      const elsewhere = join(dir, "Elsewhere");
      const hostDir = join(install, "resources", "bin");
      const helper = join(dir, "goat2-uninstall-close.ps1");
      const children: Array<ReturnType<typeof spawn>> = [];
      const start = (exe: string): void => {
        const child = spawn(exe, ["-n", "90", "127.0.0.1"], {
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
        const penExe = join(hostDir, "goat2-pen.exe");
        const independentExe = join(elsewhere, "goat2-host.exe");
        // A program of the person's own inside a folder chosen with /D=.
        const personalExe = join(install, "goat2-test-tool.exe");
        for (const target of [appExe, hostExe, penExe, independentExe, personalExe]) await copyFile(join(process.env["SystemRoot"] ?? "C:\Windows", "System32", "PING.EXE"), target);
        await writeFile(helper, buildWindowsUninstallCloseScript("goat2-test-app.exe", [
          "goat2-test-app.exe", "resources\\bin\\goat2-host.exe", "resources\\bin\\goat2-pen.exe",
        ]), "utf8");

        // The helper alone first: one leftover process is the case a missing Count would overlook.
        start(penExe);
        start(independentExe);
        start(personalExe);

        // Bounded readiness poll: the scan proof is the child's own start proof, so no fixed sleep races it.
        const scanProof = join(dir, "scan proof");
        const scanDeadline = Date.now() + 10_000;
        while (!existsSync(scanProof) && Date.now() < scanDeadline) {
          runPowerShell(helper, [install, "scan", scanProof]);
          if (!existsSync(scanProof)) await delay(100);
        }
        assert.equal(existsSync(scanProof), true, "scan did not see install-owned processes");

        start(appExe);
        start(hostExe);
        const running = (): string => spawnSync(windowsPowerShell as string, [
          "-NoLogo", "-NoProfile", "-Command",
          "Get-Process -Name goat2-test-app,goat2-host,goat2-pen,goat2-test-tool -ErrorAction SilentlyContinue | ForEach-Object { $_.Path }",
        ], { encoding: "utf8", timeout: 10_000, env: cleanHostTestEnv() }).stdout;
        const startDeadline = Date.now() + 10_000;
        while (!(running().includes(appExe) && running().includes(hostExe)) && Date.now() < startDeadline) await delay(100);
        runPowerShell(helper, [install, "close"]);
        const paths = running();
        assert.equal(paths.includes(appExe), false, "install-owned app process survived");
        assert.equal(paths.includes(hostExe), false, "install-owned host process survived");
        assert.equal(paths.includes(penExe), false, "install-owned Pen process survived");
        assert.equal(paths.includes(independentExe), true, "same-named independent host was closed");
        assert.equal(paths.includes(personalExe), true, "a program the installer did not install was closed");
      } finally {
        for (const child of children) {
          try { child.kill(); } catch { /* already closed */ }
        }
        await rm(dir, { recursive: true, force: true });
      }
    },
  );
});

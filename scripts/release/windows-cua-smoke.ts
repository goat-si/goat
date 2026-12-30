// node scripts/release/windows-cua-smoke.ts <installed app folder>
// The host of an installed Windows GOAT 2 starts its packaged computer use driver for the permission check and for an
// engine session, then stops. Both Windows release routes run this on the app their final installer installed.
import * as assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, openSync, readFileSync } from "node:fs";
import { userInfo } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { cleanHostTestEnv } from "../../apps/desktop/src/test-fixtures/cleanTestEnv.ts";
import { HostSocket } from "../lib/mobile-e2e/host-client.ts";

const [, script = "", appDir = "", asUser] = process.argv;
const bin = join(appDir, "resources", "bin");
const powershell = (command: string) =>
  spawnSync("powershell.exe", ["-NoProfile", "-Command", command], { encoding: "utf8", env: { ...process.env, NODE: process.execPath, SCRIPT: script, APP: appDir } });

if (asUser === undefined) {
  // The host refuses computer use as Administrator (ADR-0023), which a GitHub-hosted runner is: go on as a standard user.
  assert.equal(process.env["RUNNER_ENVIRONMENT"], "github-hosted", "makes a Windows user, so only on a GitHub-hosted runner");
  const run = powershell(`$ErrorActionPreference = 'Stop'
    $password = ConvertTo-SecureString "$(New-Guid)aA1!" -AsPlainText -Force
    New-LocalUser cua-smoke -Password $password | Out-Null
    Add-LocalGroupMember -SID S-1-5-32-545 -Member cua-smoke
    icacls.exe $env:APP /grant 'cua-smoke:(OI)(CI)RX' | Out-Null
    $out = (New-TemporaryFile).FullName
    $p = Start-Process $env:NODE "\`"$env:SCRIPT\`" \`"$env:APP\`" as-user" -Credential ([pscredential]::new('cua-smoke', $password)) -LoadUserProfile -WorkingDirectory $env:SystemRoot -PassThru -RedirectStandardOutput $out -RedirectStandardError "$out.err"
    $null = $p.Handle # keeps the exit code readable
    # -Wait would also wait for a driver that was left running, so the failure would never be reported.
    $ended = $p.WaitForExit(480000)
    Get-Content $out, "$out.err"
    if (-not $ended) { throw 'the smoke did not end within 8 minutes' }
    Remove-LocalUser cua-smoke
    exit $p.ExitCode`);
  console.log(run.stdout + run.stderr);
  process.exit(run.status ?? 1);
}

const drivers = () => powershell("(Get-Process cua-driver* | Where-Object Path -like \"$env:APP\\*\").Name").stdout.trim();
// Started with other credentials, this process still has the runner's folders in its environment.
const home = userInfo().homedir;
const local = join(home, "AppData", "Local");
const data = mkdtempSync(join(home, "cua-smoke-"));
const env = cleanHostTestEnv({ GOAT2_DATA_DIR: data, GOAT2_HOST_PORT: "0", USERPROFILE: home, APPDATA: join(home, "AppData", "Roaming"), LOCALAPPDATA: local, TEMP: join(local, "Temp"), TMP: join(local, "Temp") });
const logPath = join(home, "cua-smoke.log");
const log = openSync(logPath, "w");
const host = spawn(join(bin, "goat2-host.exe"), [], { env, stdio: ["pipe", log, log] });
const stopped = once(host, "exit");
try {
  let record: { port: number; token: string } | undefined;
  for (let i = 0; record === undefined; i += 1) {
    assert.ok(i < 180 && host.exitCode === null, "goat2-host did not start");
    await sleep(500);
    try { record = JSON.parse(readFileSync(join(data, "host.json"), "utf8")); } catch {}
  }
  const socket = await HostSocket.connect(record.port, record.token);
  const deadline = Date.now() + 90_000; // the host itself gives a check up after 25 s
  let check: Record<string, unknown>;
  do {
    assert.ok(Date.now() < deadline, "permission check: still no answer after 90 s");
    check = (await socket.command({ type: "computer_use_permissions" }))["computerUsePermissions"] as typeof check;
  } while (String(check["nextStep"]).includes("still checking"));
  assert.equal(check["state"], "ready", "permission check: " + String(check["nextStep"]));
  if (process.arch === "arm64") console.log("::warning::win-arm64: no engine session was started, because screen cells do not run on this runner. Only the permission check started the driver, so a pass does not show that computer use works on arm64.");
  else {
    const repl = spawnSync(join(bin, "goat2.exe"), ["repl", "await screen.list_apps({})"], { env, encoding: "utf8", timeout: 90_000 });
    assert.equal(repl.status, 0, "engine session: " + repl.stdout + repl.stderr);
    assert.notEqual(drivers(), "", "the engine session runs no driver of this install");
  }
} finally {
  host.stdin?.end();
  await Promise.race([stopped, sleep(60_000).then(() => host.kill())]);
  // The driver's own lines only: the rest of a host log can hold its token.
  console.log(readFileSync(logPath, "utf8").split("\n").filter((line) => line.includes("goat2_host::cua")).join("\n"));
}
assert.equal(host.exitCode, 0, "goat2-host did not stop cleanly");
assert.equal(drivers(), "", "a driver outlived the host");
assert.doesNotMatch(readFileSync(logPath, "utf8"), /permissions check:/, "the host logged a failed permission check");
console.log("The packaged driver started, answered and stopped (" + process.arch + ").");
process.exit(0);

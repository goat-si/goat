// The goat2 command of the Windows desktop app: the launchers in the folder setup puts on the user PATH
// (windows-nsis-path.ts). resources\bin itself never goes on the PATH: connecting to a computer looks up goat2-host and
// goat2-pen there (crates/goat2-host-service/src/ssh/host_prepare_windows.rs) and would take the app's own ones for an
// installed server.

/** Relative to the install folder. Nothing but the launchers is in it. */
export const WINDOWS_CLI_DIR = "resources\\cli";

const CMD_LAUNCHER = [
  "@echo off",
  "setlocal",
  "goto start",
  ":find",
  'set "GOAT2_CLI_DIR=%~dp0"',
  "exit /b",
  ":start",
  "call :find",
  '"%GOAT2_CLI_DIR%..\\bin\\goat2.exe" %*',
  "",
].join("\r\n");

export interface WindowsCliLauncher {
  readonly rel: string;
  readonly text: string;
}

/**
 * goat2.cmd is for cmd and PowerShell, goat2 for Git Bash, which does not look for .cmd files. cmd gives the wrong %~dp0
 * to a script started as "goat2" in quotes from the PATH, except inside a called label (npm's launchers do the same).
 */
export function windowsCliLaunchers(): readonly WindowsCliLauncher[] {
  return [
    { rel: WINDOWS_CLI_DIR + "\\goat2.cmd", text: CMD_LAUNCHER },
    { rel: WINDOWS_CLI_DIR + "\\goat2", text: '#!/usr/bin/env sh\nexec "$(dirname "$0")/../bin/goat2.exe" "$@"\n' },
  ];
}

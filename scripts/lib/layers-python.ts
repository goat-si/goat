import * as NodeChildProcess from "node:child_process";

/**
 * Python for scripts/check-layers.py. Stock Windows installs ship python.exe and the py launcher but no
 * python3.exe, and the Microsoft Store aliases on PATH exit 9009, so Windows takes the first name that runs.
 */
export function layersPython(): string {
  if (process.platform !== "win32") return "python3";
  for (const name of ["python3", "python", "py"]) {
    if (NodeChildProcess.spawnSync(name, ["--version"], { stdio: "ignore" }).status === 0) return name;
  }
  throw new Error("scripts/check-layers.py needs Python 3, but none of python3, python or py runs on PATH.");
}

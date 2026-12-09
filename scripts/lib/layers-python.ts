import * as NodeChildProcess from "node:child_process";

/**
 * Python for scripts/check-layers.py. Stock Windows installs ship python.exe and the py launcher but no
 * python3.exe, and the Microsoft Store aliases on PATH exit 9009, so Windows takes the first name that runs
 * Python 3 (a Python 2 python.exe would die on the f-strings in check-layers.py).
 */
export function layersPython(): string {
  if (process.platform !== "win32") return "python3";
  const isPython3 = ["-c", "import sys; sys.exit(0 if sys.version_info[0] >= 3 else 1)"];
  for (const name of ["python3", "python", "py"]) {
    if (NodeChildProcess.spawnSync(name, isPython3, { stdio: "ignore", timeout: 10_000 }).status === 0) return name;
  }
  throw new Error("scripts/check-layers.py needs Python 3, but none of python3, python or py runs on PATH.");
}

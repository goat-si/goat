// The goat2-host-src-lines ratchet's measurement (moved out of ratchets.ts to keep that file within its line budget).
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { countLines } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

/** One finding per .rs file under crates/goat2-host/src, weighted by its line count. */
export function measureHostFacadeLines(repoRoot: string): RatchetFinding[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "crates/goat2-host/src"],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const findings: RatchetFinding[] = [];
  for (const entry of raw.split("\0")) {
    if (!entry.endsWith(".rs")) continue;
    let text: string;
    try {
      text = NodeFS.readFileSync(NodePath.join(repoRoot, entry), "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") continue; // a tracked deletion
      throw error;
    }
    const lines = countLines(text);
    findings.push({ ratchet: "goat2-host-src-lines", file: entry, line: lines, detail: `${lines} lines`, weight: lines });
  }
  return findings.sort((a, b) => b.line - a.line);
}

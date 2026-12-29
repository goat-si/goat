import * as NodeChildProcess from "node:child_process";
import { join } from "node:path";
import { layersPython } from "./layers-python.ts";
import type { RatchetFinding } from "./ratchets.ts";

interface LayerReport {
  readonly missing: readonly { readonly crate: string; readonly manifest: string }[];
  readonly violations: readonly { readonly crate: string; readonly manifest: string; readonly detail: string }[];
}

/** scripts/check-layers.py over the Cargo.toml files (no cargo needed); it exits 1 when it finds anything. */
export function measureCrateLayers(repoRoot: string): { missing: RatchetFinding[]; violations: RatchetFinding[] } {
  let stdout: string;
  try {
    stdout = NodeChildProcess.execFileSync(layersPython(), ["-I", join(import.meta.dirname, "../check-layers.py"), "--root", repoRoot, "--manifests", "--json"], {
      cwd: repoRoot,
      encoding: "utf8",
    });
  } catch (error) {
    const failed = error as { status?: number; stdout?: string };
    if (failed.status !== 1 || !failed.stdout) throw error;
    stdout = failed.stdout;
  }
  const report = JSON.parse(stdout) as LayerReport;
  return {
    missing: report.missing.map((m) => ({
      ratchet: "crates-without-layer" as const,
      file: m.manifest,
      line: 1,
      detail: `${m.crate} has no [package.metadata.goat2] layer`,
    })),
    violations: report.violations.map((v) => ({
      ratchet: "crate-layer-violations" as const,
      file: v.manifest,
      line: 1,
      detail: `${v.crate}: ${v.detail}`,
    })),
  };
}

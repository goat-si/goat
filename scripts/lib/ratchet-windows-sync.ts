import { isProductionRust, rustProductionMask } from "./ratchet-source.ts";
import { maskUnixRustItems } from "./ratchet-windows-spawns.ts";
import type { RatchetFinding } from "./ratchets.ts";

// FlushFileBuffers needs write access. On Windows `File::open` opens read-only: a folder opened this way fails
// with ERROR_ACCESS_DENIED and a read-only file handle cannot be flushed, so `File::open(dir)?.sync_all()` fails
// a write that already succeeded (fuck-powershell fsync-readonly-handle-eperm;
// docs/design/windows-landmine-audit.md WA-1). NTFS journals renames, so such a sync stays Unix-only:
// `#[cfg(unix)]`, or best effort whose result is ignored (`if let Ok(folder) = File::open(dir)`,
// `let _ = File::open(dir).and_then(..)`). One statement that opens with File::open and syncs in the same
// chain is the pattern.
const READONLY_SYNC =
  /(?<!\blet\s+_\s*=\s*(?:\w+\s*::\s*)*)\bFile\s*::\s*open\s*\([^;{}]*?\)[^;{}]*?\.\s*sync_(?:all|data)\s*\(\s*\)/gu;

/** Production Rust that syncs a read-only `File::open` handle outside Unix-only code. */
export function windowsReadonlySyncFindings(file: string, text: string): RatchetFinding[] {
  if (!isProductionRust(file)) return [];
  const code = maskUnixRustItems(text, rustProductionMask(text));
  const findings: RatchetFinding[] = [];
  for (const m of code.matchAll(READONLY_SYNC)) {
    const line = code.slice(0, m.index).split("\n").length;
    findings.push({ ratchet: "windows-readonly-sync", file, line, detail: "sync of a read-only File::open handle outside cfg(unix)" });
  }
  return findings;
}

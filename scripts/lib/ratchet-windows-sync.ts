import { isProductionRust, rustProductionMask } from "./ratchet-source.ts";
import { maskUnixRustItems } from "./ratchet-windows-spawns.ts";
import type { RatchetFinding } from "./ratchets.ts";

// FlushFileBuffers needs write access. On Windows `File::open` opens read-only: a folder opened this way fails
// with ERROR_ACCESS_DENIED and a read-only file handle cannot be flushed, so `File::open(dir)?.sync_all()` fails
// a write that already succeeded (fuck-powershell fsync-readonly-handle-eperm;
// docs/design/windows-landmine-audit.md WA-1). NTFS journals renames, so such a sync stays Unix-only
// (`#[cfg(unix)]`) or is best effort: its error neither propagates (`?`) nor becomes a value
// (`let _ = ...;`, an expression statement `....ok();`, or `if let Ok(folder) = File::open(dir) { .. }`).
// The pattern is one statement that opens with File::open and syncs in the same chain; an open and a sync in
// two statements, or a closure with braces in between, is not seen.
const READONLY_SYNC = /\bFile\s*::\s*open\s*\([^;{}]*?\)[^;{}]*?\.\s*sync_(?:all|data)\s*\(\s*\)/gu;

function statementAround(code: string, start: number, end: number): { prefix: string; rest: string; terminated: boolean } {
  let from = start;
  while (from > 0 && !";{}".includes(code[from - 1] ?? "")) from--;
  let to = end;
  while (to < code.length && !";{}".includes(code[to] ?? "")) to++;
  return { prefix: code.slice(from, start), rest: code.slice(end, to), terminated: code[to] === ";" };
}

/** Production Rust that syncs a read-only `File::open` handle outside Unix-only code. */
export function windowsReadonlySyncFindings(file: string, text: string): RatchetFinding[] {
  if (!isProductionRust(file)) return [];
  const code = maskUnixRustItems(text, rustProductionMask(text));
  const findings: RatchetFinding[] = [];
  for (const m of code.matchAll(READONLY_SYNC)) {
    const start = m.index ?? 0;
    const { prefix, rest, terminated } = statementAround(code, start, start + m[0].length);
    const propagates = /\?/u.test(prefix + m[0] + rest);
    const discarded = terminated && (/\blet\s+_\s*=\s*(?:\w+\s*::\s*)*$/u.test(prefix) || /^\s*(?:\w+\s*::\s*)*$/u.test(prefix));
    if (!propagates && discarded) continue;
    findings.push({ ratchet: "windows-readonly-sync", file, line: code.slice(0, start).split("\n").length, detail: "sync of a read-only File::open handle outside cfg(unix)" });
  }
  return findings;
}

// std's split_paths reads a quote as opening a span that an unmatched quote never closes, hiding every
// later PATH entry on Windows (fuck-powershell path-unmatched-quote-swallows, WA-7): production Rust
// splits PATH through goat2_engine_api::path_env::split_paths, which owns the one std call.
// `std::env::split_paths`, `env::split_paths` after `use std::env` (never `path_env::split_paths`),
// and `use std::env::{..split_paths..}`, which lets a bare `split_paths(` through.
const STD_SPLIT_PATHS =
  /(?<![\w:])(?:std\s*::\s*)?env\s*::\s*split_paths\b|\buse\s+std\s*::\s*env\s*::\s*\{[^}]*\bsplit_paths\b/gu;

/** Production Rust calling std::env::split_paths outside goat2_engine_api::path_env (Unix-only code aside). */
export function windowsSplitPathsFindings(file: string, text: string): RatchetFinding[] {
  if (!isProductionRust(file) || file === "crates/goat2-engine-api/src/path_env.rs") return [];
  const code = maskUnixRustItems(text, rustProductionMask(text));
  return [...code.matchAll(STD_SPLIT_PATHS)].map((m) => ({
    ratchet: "windows-split-paths" as const,
    file,
    line: code.slice(0, m.index).split("\n").length,
    detail: "std::env::split_paths instead of goat2_engine_api::path_env::split_paths",
  }));
}

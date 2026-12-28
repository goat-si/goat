// The write check that runs before anything else in main.ts writes to GOAT2_DATA_DIR (#5639), once desktopDataDir.ts has
// accepted the path and made the folder. A folder GOAT cannot write to (read-only, wrong owner, a full disk) used to throw from module evaluation (mkdirSync of the logs
// folder), and Electron then kept a windowless process with no dialog, no log and nothing on stderr. The check creates
// the data and logs folders and writes and removes one probe file; main.ts then shows why and exits instead of booting.
// Data never moves to another folder.
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

/** sysexits EX_CONFIG: the app cannot start with this configuration. */
export const DATA_DIR_EXIT_CODE = 78;

/** refused: the path itself is not allowed (sensitivePath.ts), so nothing was created or checked there. */
export type DataDirProblemKind = "unwritable" | "full" | "failed" | "refused";

export interface DataDirProblem {
  readonly kind: DataDirProblemKind;
  /** The folder or file the failing call named (the data folder when the error names none); null for a refused path. */
  readonly path: string | null;
  readonly code: string | null;
  readonly message: string;
}

export interface DataDirFs {
  mkdirSync(path: string, options: { readonly recursive: true }): unknown;
  writeFileSync(path: string, data: string, options: { readonly flag: "w"; readonly mode: number }): void;
  rmSync(path: string, options: { readonly force: true }): void;
}

const nodeFs: DataDirFs = { mkdirSync, writeFileSync, rmSync };

const UNWRITABLE = new Set(["EACCES", "EPERM", "EROFS"]);
const FULL = new Set(["ENOSPC", "EDQUOT"]);

export function dataDirProblemOf(error: unknown, dataDir: string): DataDirProblem {
  const record = (error ?? {}) as { readonly code?: unknown; readonly path?: unknown; readonly message?: unknown };
  const code = typeof record.code === "string" ? record.code : null;
  const kind: DataDirProblemKind = code !== null && UNWRITABLE.has(code) ? "unwritable" : code !== null && FULL.has(code) ? "full" : "failed";
  const path = typeof record.path === "string" && record.path.length > 0 ? record.path : dataDir;
  const message = typeof record.message === "string" && record.message.length > 0 ? record.message : String(error);
  return { kind, path, code, message };
}

/** Null when GOAT can write to its data folder; the reason it cannot otherwise. Never throws. */
export function checkDataDirWritable(input: {
  readonly dataDir: string;
  readonly logsDir: string;
  readonly pid: number;
  readonly fs?: DataDirFs;
}): DataDirProblem | null {
  const fs = input.fs ?? nodeFs;
  const probe = join(input.dataDir, ".goat2-write-check-" + String(input.pid));
  try {
    fs.mkdirSync(input.dataDir, { recursive: true });
    fs.mkdirSync(input.logsDir, { recursive: true });
    // mkdir of a folder that exists succeeds on a read-only one: only a write proves the folder takes files.
    fs.writeFileSync(probe, "", { flag: "w", mode: 0o600 });
    fs.rmSync(probe, { force: true });
    return null;
  } catch (error) {
    return dataDirProblemOf(error, input.dataDir);
  }
}

/** The one stderr line a launch from a terminal (or a log collector) gets. */
export function dataDirProblemLine(problem: DataDirProblem): string {
  const line = "GOAT 2 cannot use its data folder" + (problem.path === null ? "" : " " + problem.path) + (problem.code ? " (" + problem.code + ")" : "") + ": " + problem.message;
  return line.replace(/[\r\n]+/gu, " ");
}

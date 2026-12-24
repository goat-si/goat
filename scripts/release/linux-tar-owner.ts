// Who the files of a Linux release archive belong to: written by package-platform-release.ts, checked by
// verify-release-artifacts.ts.
import type { CommandRunner } from "./release-types.ts";

/**
 * GNU tar options: every file belongs to root. Unpacked as root the archive keeps the ids it carries, and the build
 * runner's could be another account's on that computer, which could then change the app. Linux packages are built on Linux.
 */
export const LINUX_TAR_OWNER_ARGS = ["--owner=0", "--group=0", "--numeric-owner"] as const;

/**
 * Entries of a Linux archive that do not belong to root. Unpacked as root an archive keeps the ids it carries, and the
 * build runner's may be another account's on that computer.
 */
export async function tarOwnerProblems(tarPath: string, tarName: string, runner: CommandRunner): Promise<readonly string[]> {
  const list = await runner("tar", ["-tvzf", tarPath, "--numeric-owner"]);
  if (list.exitCode !== 0) return [`${tarName}: tar -tvzf failed: ${(list.stderr || list.stdout).trim()}`];
  const foreign = list.stdout.split(/\r?\n/u).filter((line) => line.trim().length > 0 && line.trim().split(/\s+/u)[1] !== "0/0");
  return foreign.length === 0 ? [] : [`${tarName}: ${foreign.length} entries do not belong to root (0/0), first: ${foreign[0] as string}`];
}

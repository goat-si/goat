import { execFile as nodeExecFile } from "node:child_process";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";

export interface LinuxDesktopEntryRefreshOptions {
  readonly execPath: string;
  readonly iconPath?: string;
  readonly startupWmClass?: string;
  readonly applicationsDir?: string;
  readonly iconsDir?: string;
  readonly execFile?: (file: string, args: readonly string[]) => Promise<void>;
  readonly log?: (line: string) => void;
}

function defaultExecFile(file: string, args: readonly string[]): Promise<void> {
  return new Promise((resolve, reject) => {
    nodeExecFile(file, [...args], { timeout: 5_000, windowsHide: true }, (error) => {
      if (error) reject(error);
      else resolve();
    });
  });
}

/**
 * L6: Refreshes user `~/.local/share/applications/goat2-desktop*.desktop` entries so `Exec=`,
 * `Icon=`, and `StartupWMClass=` remain in sync after an in-place tarball or AppImage update,
 * then runs bounded non-fatal `update-desktop-database` and `gtk-update-icon-cache`.
 */
export async function refreshLinuxDesktopEntries(options: LinuxDesktopEntryRefreshOptions): Promise<readonly string[]> {
  const home = homedir();
  const applicationsDir = options.applicationsDir ?? join(home, ".local", "share", "applications");
  const iconsDir = options.iconsDir ?? join(home, ".local", "share", "icons", "hicolor");
  const run = options.execFile ?? defaultExecFile;

  let names: string[];
  try {
    names = await readdir(applicationsDir);
  } catch {
    return [];
  }

  const updated: string[] = [];
  const escapedExec = /\s/u.test(options.execPath) ? `"${options.execPath}"` : options.execPath;
  const resolvedIcon = options.iconPath ?? join(dirname(options.execPath), "icon.png");

  for (const name of names) {
    if (!name.startsWith("goat2-desktop") || !name.endsWith(".desktop")) continue;
    const filePath = join(applicationsDir, name);
    try {
      const original = await readFile(filePath, "utf8");
      let next = original.replace(/^Exec=.*$/mu, `Exec=${escapedExec} %U`);
      if (resolvedIcon.length > 0 && /^Icon=/mu.test(next)) {
        next = next.replace(/^Icon=.*$/mu, `Icon=${resolvedIcon}`);
      }
      if (options.startupWmClass) {
        if (/^StartupWMClass=/mu.test(next)) {
          next = next.replace(/^StartupWMClass=.*$/mu, `StartupWMClass=${options.startupWmClass}`);
        } else {
          next = `${next.trimEnd()}\nStartupWMClass=${options.startupWmClass}\n`;
        }
      }
      if (next !== original) {
        await writeFile(filePath, next, "utf8");
        updated.push(filePath);
      }
    } catch (error) {
      options.log?.(`linux desktop entry refresh skipped ${name}: ${String(error)}`);
    }
  }

  if (updated.length > 0) {
    await run("update-desktop-database", [applicationsDir]).catch(() => undefined);
    await run("gtk-update-icon-cache", ["-f", "-t", iconsDir]).catch(() => undefined);
  }
  return updated;
}

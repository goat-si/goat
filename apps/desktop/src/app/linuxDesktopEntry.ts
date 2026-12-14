import { execFile as nodeExecFile } from "node:child_process";
import { constants } from "node:fs";
import { access, mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join } from "node:path";

export interface LinuxDesktopEntryRefreshOptions {
  readonly execPath: string;
  readonly scheme?: string;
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

function dataHome(): string {
  const xdg = process.env.XDG_DATA_HOME;
  return xdg && isAbsolute(xdg) ? xdg : join(homedir(), ".local", "share");
}

function escapeEntryValue(value: string): string {
  return value.replaceAll("\\", "\\\\").replaceAll("\n", "\\n").replaceAll("\r", "\\r").replaceAll("\t", "\\t");
}

function quoteExecPath(path: string): string {
  // Exec's double-quoted argument escapes are interpreted after desktop-entry value escaping.
  return escapeEntryValue(`"${path.replace(/[\\`"$]/gu, "\\$&").replaceAll("%", "%%")}"`);
}

function updateEntryKey(section: string, key: string, value: (current: string) => string): string {
  const line = new RegExp(`^[\\t ]*${key}[\\t ]*=[\\t ]*([^\\r\\n]*)`, "mu");
  if (line.test(section)) {
    return section.replace(line, (_, current: string) => `${key}=${value(current)}`);
  }
  const eol = section.includes("\r\n") ? "\r\n" : "\n";
  return section.replace(/^[^\r\n]+/u, (header) => `${header}${eol}${key}=${value("")}`);
}

/** Register the launcher shipped next to the executable before setting its URL association. */
export async function registerLinuxTarballDesktopEntry(options: LinuxDesktopEntryRefreshOptions): Promise<boolean> {
  const name = basename(options.execPath);
  if (name !== "goat2-desktop" && name !== "goat2-desktop-nightly") return false;
  const dir = dirname(options.execPath);
  const wrapper = join(dir, `${name}.sh`);
  const entryName = `${name}.desktop`;
  let original: string;
  try {
    await access(wrapper, constants.X_OK);
    original = await readFile(join(dir, entryName), "utf8");
  } catch {
    return false;
  }
  const applicationsDir = options.applicationsDir ?? join(dataHome(), "applications");
  const filePath = join(applicationsDir, entryName);
  const existing = await readFile(filePath, "utf8").catch(() => undefined);
  const scheme = name === "goat2-desktop-nightly" ? "goat2-nightly" : "goat2";
  if (options.scheme !== undefined && options.scheme !== scheme) return false;
  const mime = `x-scheme-handler/${scheme}`;
  const text = (existing ?? original).replace(/^[\t ]*\[Desktop Entry\][\t ]*(?:\r?\n(?![\t ]*\[)[^\r\n]*)*/mu, (section) => {
    // GLib validates the first word before decoding percent field codes. Keep the extracted
    // path as an argument to env so paths containing a literal percent sign can be launched.
    const command = updateEntryKey(section, "Exec", () => `env -- ${quoteExecPath(wrapper)} %U`);
    const tryExec = updateEntryKey(command, "TryExec", () => escapeEntryValue(wrapper));
    const icon = updateEntryKey(tryExec, "Icon", () => escapeEntryValue(join(dir, "icon.png")));
    return updateEntryKey(icon, "MimeType", (current) => {
      const entries = current.split(";").map((entry) => entry.trim()).filter(Boolean);
      if (entries.includes(mime)) return current;
      return [...entries, mime, ""].join(";");
    });
  });
  await mkdir(applicationsDir, { recursive: true });
  const run = options.execFile ?? defaultExecFile;
  if (text !== existing) {
    await writeFile(filePath, text, "utf8");
    await run("update-desktop-database", [applicationsDir]).catch(() => undefined);
  }
  await run("xdg-mime", ["default", entryName, mime]);
  return true;
}

/**
 * L6: Refreshes user `~/.local/share/applications/goat2-desktop*.desktop` entries so `Exec=`,
 * `Icon=`, and `StartupWMClass=` remain in sync after an in-place tarball or AppImage update,
 * then runs bounded non-fatal `update-desktop-database` and `gtk-update-icon-cache`.
 */
export async function refreshLinuxDesktopEntries(options: LinuxDesktopEntryRefreshOptions): Promise<readonly string[]> {
  const applicationsDir = options.applicationsDir ?? join(dataHome(), "applications");
  const iconsDir = options.iconsDir ?? join(dataHome(), "icons", "hicolor");
  const run = options.execFile ?? defaultExecFile;

  let names: string[];
  try {
    names = await readdir(applicationsDir);
  } catch {
    return [];
  }

  const updated: string[] = [];
  const escapedExec = quoteExecPath(options.execPath);
  const resolvedIcon = options.iconPath ?? join(dirname(options.execPath), "icon.png");

  const scheme = options.scheme ?? (basename(options.execPath) === "goat2-desktop-nightly" ? "goat2-nightly" : "goat2");
  for (const name of names) {
    if (!name.startsWith("goat2-desktop") || !name.endsWith(".desktop")) continue;
    const filePath = join(applicationsDir, name);
    try {
      const original = await readFile(filePath, "utf8");
      if (!original.split(/\r?\n/u).some((line) => line.startsWith("MimeType=") &&
        line.slice("MimeType=".length).split(";").includes(`x-scheme-handler/${scheme}`))) continue;
      let next = original.replace(/^Exec=.*$/mu, () => `Exec=env -- ${escapedExec} %U`);
      if (resolvedIcon.length > 0 && /^Icon=/mu.test(next)) {
        next = next.replace(/^Icon=.*$/mu, () => `Icon=${escapeEntryValue(resolvedIcon)}`);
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

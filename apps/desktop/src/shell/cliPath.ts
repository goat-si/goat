// GUI launches can miss shell shims when the login-shell probe fails or times out.
const POSIX_PATH_DELIMITER = ":";
const WIN32_PATH_DELIMITER = ";";

export const POSIX_LOGIN_SHELL_PROBE_TIMEOUT_MS = 10_000;

export const LOGIN_SHELL_RETRY_DELAYS_MS: ReadonlyArray<number> = [30_000, 120_000, 600_000];

// Never trimmed: a folder name may end in a space.
const withoutTrailingSlash = (entry: string): string => entry.replace(/(?<=.)\/+$/u, "");
const withoutTrailingWinSlash = (entry: string): string => entry.replace(/(?<=[^:\\])[\\/]+$/u, "");

export function wellKnownCliDirs(
  platform: NodeJS.Platform,
  home: string | undefined,
  appData?: string | undefined,
): ReadonlyArray<string> {
  if (platform === "win32") {
    const dirs: string[] = [];
    const ad = withoutTrailingWinSlash(appData ?? "");
    if (/^[a-zA-Z]:[\\/]/u.test(ad) && !ad.includes(WIN32_PATH_DELIMITER)) {
      dirs.push(`${ad}\\npm`);
    }
    const root = withoutTrailingWinSlash(home ?? "");
    if (/^[a-zA-Z]:[\\/]/u.test(root) && !root.includes(WIN32_PATH_DELIMITER)) {
      dirs.push(
        `${root}\\.local\\bin`,
        `${root}\\.volta\\bin`,
        `${root}\\.bun\\bin`,
        `${root}\\.cargo\\bin`,
      );
    }
    return dirs;
  }
  if (platform !== "darwin" && platform !== "linux") return [];
  const root = withoutTrailingSlash(home ?? "");
  const perUser = root.startsWith("/") && root !== "/" && !root.includes(POSIX_PATH_DELIMITER);
  const perUserDirs = perUser
    ? [
        `${root}/.local/bin`,
        `${root}/.bun/bin`,
        `${root}/.npm-global/bin`,
        `${root}/.volta/bin`,
        `${root}/.cargo/bin`,
        `${root}/.nodenv/shims`,
        `${root}/.asdf/shims`,
        `${root}/.local/share/mise/shims`,
        `${root}/.nvm/current/bin`,
        ...(platform === "darwin"
          ? [`${root}/Library/pnpm`, `${root}/Library/Application Support/fnm/aliases/default/bin`]
          : [`${root}/.local/share/pnpm`, `${root}/.local/share/fnm/aliases/default/bin`]),
      ]
    : [];
  return [
    ...perUserDirs,
    platform === "darwin" ? "/opt/homebrew/bin" : "/home/linuxbrew/.linuxbrew/bin",
    "/usr/local/bin",
  ];
}

// Append even missing directories for future installs. Preserve shell precedence and empty entries (cwd).
// Leave an unset PATH alone or the fallback list would hide system tools.
export function appendWellKnownCliDirs<Value extends string | null | undefined>(
  pathValue: Value,
  platform: NodeJS.Platform,
  home: string | undefined,
  appData?: string | undefined,
): Value | string {
  if (!pathValue) return pathValue;
  const delim = platform === "win32" ? WIN32_PATH_DELIMITER : POSIX_PATH_DELIMITER;
  const normalize = (entry: string) =>
    platform === "win32" ? withoutTrailingWinSlash(entry).toLowerCase() : withoutTrailingSlash(entry);
  const present = new Set(pathValue.split(delim).map(normalize));
  const missing = wellKnownCliDirs(platform, home, appData).filter((directory) => !present.has(normalize(directory)));
  if (missing.length === 0) return pathValue;
  return [pathValue, ...missing].join(delim);
}

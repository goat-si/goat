// Adapted from GOAT v1 packages/shared/src/cliPath.ts (origin/dev 916b5ccc1b2), extended with
// common version-manager / package-manager shims and Windows user CLI folders so GUI-launched
// hosts find CLIs even when login-shell probing fails or times out.
const POSIX_PATH_DELIMITER = ":";
const WIN32_PATH_DELIMITER = ";";

/** VS Code's default for the same probe (application.shellEnvironmentResolutionTimeout). */
export const POSIX_LOGIN_SHELL_PROBE_TIMEOUT_MS = 10_000;

/** Gaps before each further login-shell probe after one fails; the length bounds the retries. */
export const LOGIN_SHELL_RETRY_DELAYS_MS: ReadonlyArray<number> = [30_000, 120_000, 600_000];

// Never trimmed: a folder name may end in a space.
const withoutTrailingSlash = (entry: string): string => entry.replace(/(?<=.)\/+$/u, "");
const withoutTrailingWinSlash = (entry: string): string => entry.replace(/(?<=[^:\\])[\\/]+$/u, "");

/**
 * Where vendor installers and Node/Rust version managers put CLIs without a shell profile's help:
 * ~/.local/bin, ~/.bun/bin, ~/.npm-global/bin, ~/.volta/bin, ~/.cargo/bin, nodenv/asdf/mise/nvm/fnm
 * stable bin/shim dirs, pnpm global bin, Homebrew, and /usr/local/bin on POSIX; user npm/local/volta/
 * bun/cargo dirs on Windows.
 */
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

/**
 * Adds the well-known folders after everything already on PATH, so they never reorder or shadow
 * what the person's shell chose. They are added whether or not they exist yet: an installer run
 * later creates them. A missing PATH stays missing, since naming only these would hide /usr/bin.
 * The existing value is never rewritten: an empty component means the working directory.
 */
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

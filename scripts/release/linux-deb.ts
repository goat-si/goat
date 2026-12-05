import { chmod, copyFile, lstat, mkdir, rename, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { linuxDebPackageName, linuxDebVersion, requireCommand, type CommandRunner, type CrossArch, type ReleaseChannel } from "./release-types.ts";

interface DebOptions {
  readonly root: string;
  readonly appDir: string;
  readonly debPath: string;
  readonly helperPath: string;
  readonly channel: ReleaseChannel;
  readonly arch: CrossArch;
  readonly version: string;
}

// Called after archiving the portable distribution. Only the Debian package owns a SUID sandbox.
export async function buildLinuxDeb(options: DebOptions, runner: CommandRunner): Promise<void> {
  const { root, channel } = options;
  const name = linuxDebPackageName(channel);
  const installPath = `/opt/${name}`;
  const app = join(root, installPath);
  const menu = join(root, "usr/share/applications");
  await mkdir(menu, { recursive: true });
  await mkdir(join(root, "DEBIAN"), { recursive: true });
  await mkdir(join(root, "opt"));
  await rename(options.appDir, app);
  const sandbox = join(app, "chrome-sandbox");
  if (!(await lstat(sandbox)).isFile()) throw new Error("Expected a regular chrome-sandbox executable");
  await chmod(sandbox, 0o4755);
  await copyFile(options.helperPath, join(app, "install-update"));
  await chmod(join(app, "install-update"), 0o755);
  const displayName = channel === "nightly" ? "GOAT 2 (Nightly)" : "GOAT 2";
  await writeFile(join(menu, name + ".desktop"), [
    "[Desktop Entry]", "Type=Application", `Name=${displayName}`,
    `Exec=${installPath}/${name} %U`, `TryExec=${installPath}/${name}`,
    `Icon=${installPath}/icon.png`, "Terminal=false", "Categories=Development;Utility;",
    `StartupWMClass=${displayName}`, "",
  ].join("\n"));
  const depends = [
    "libasound2t64 | libasound2", "libatspi2.0-0t64 | libatspi2.0-0", "libatomic1", "libgbm1",
    "libgtk-3-0t64 | libgtk-3-0", "libnss3", "libsecret-1-0", "libxss1", "libxtst6",
    "xdg-utils", "apt", "python3", "openssl", "pkexec | policykit-1",
  ];
  await writeFile(join(root, "DEBIAN/control"), [
    `Package: ${name}`, `Version: ${linuxDebVersion(options.version)}`,
    `Architecture: ${options.arch === "x64" ? "amd64" : "arm64"}`,
    "Maintainer: GOAT <jun@lidgeai.com>", "Section: devel", "Priority: optional",
    `Depends: ${depends.join(", ")}`, `Description: ${displayName} desktop application`, "",
  ].join("\n"));
  // Builder umasks vary. No group or world writer may replace the installed key,
  // privileged helper, Electron executable, or any of their parent directories.
  await requireCommand(runner, "chmod", ["-R", "go-w", root]);
  await requireCommand(runner, "dpkg-deb", ["--root-owner-group", "-Zxz", "-z2", "--build", root, options.debPath]);
}

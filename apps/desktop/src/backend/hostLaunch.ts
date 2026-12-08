// How the desktop app starts goat2-host.
//
// macOS 27 gives a program that has no app bundle of its own (Playwright's chrome-headless-shell, a CLI
// that touches AppKit) the LaunchServices identity of its nearest registered ancestor process. Under a
// host this app starts directly, that ancestor is the app: every headless browser an agent starts showed
// as a second "GOAT 2" in the Dock (Foreground, then UIElement). macOS 26 gives such programs their own
// name, so it never showed there.
//
// On macOS the packaged app therefore starts the host through "<App> Host.app" (LSBackgroundOnly,
// apps/desktop/native/host-launcher, built by scripts/build-dev-app.sh). Its launcher checks in with
// LaunchServices as that background bundle and then execs goat2-host in place, so the host keeps its
// pid (exit code, stdin and process group for HostSupervisor), its path (Contents/Resources/bin, where it
// finds its siblings) and the app as its responsible process (TCC grants, computer use), while programs
// below it take the background helper's identity, which has no Dock tile.
import { posix } from "node:path";

export interface HostLaunch {
  readonly command: string;
  readonly args: readonly string[];
  /** Packaged macOS app without its Host.app launcher (a broken bundle): the host starts directly. */
  readonly launcherMissing: boolean;
}

/** <App>.app/Contents/Frameworks/<App> Host.app/Contents/MacOS/<App> Host, from the app's main executable. */
export function hostLauncherPath(execPath: string): string | null {
  const macOS = posix.dirname(execPath);
  const contents = posix.dirname(macOS);
  if (posix.basename(macOS) !== "MacOS" || posix.basename(contents) !== "Contents") return null;
  const name = `${posix.basename(execPath)} Host`;
  return posix.join(contents, "Frameworks", `${name}.app`, "Contents", "MacOS", name);
}

export function hostLaunch(input: {
  readonly platform: NodeJS.Platform;
  readonly packaged: boolean;
  readonly hostBinary: string;
  /** The app's main executable (process.execPath). */
  readonly execPath: string;
  readonly isExecutable: (path: string) => boolean;
}): HostLaunch {
  if (input.platform === "darwin" && input.packaged) {
    const launcher = hostLauncherPath(input.execPath);
    if (launcher !== null && input.isExecutable(launcher)) {
      return { command: launcher, args: [input.hostBinary], launcherMissing: false };
    }
    return { command: input.hostBinary, args: [], launcherMissing: true };
  }
  return { command: input.hostBinary, args: [], launcherMissing: false };
}

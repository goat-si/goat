// On macOS 27, unbundled children inherit their nearest registered ancestor's Dock identity.
// Host.app registers as background-only before exec, preserving the host PID and the app's TCC responsibility.
import { posix } from "node:path";

export interface HostLaunch {
  readonly command: string;
  readonly args: readonly string[];
  /** Packaged macOS app without its Host.app launcher (a broken bundle): the host starts directly. */
  readonly launcherMissing: boolean;
}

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

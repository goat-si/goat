import { cp, mkdir, readdir, rm, symlink, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import type { ExecFileResult, InPlaceUpdateDeps } from "../updates/applyVerifiedUpdate.ts";

/** Test double for the programs the in-place updater runs; records every call. */
export interface FakeInPlaceOptions {
  readonly appName?: string;
  /** Extra top-level .app bundles the archive/disk image carries (ambiguity test). */
  readonly extraApps?: readonly string[];
  /** Make the archived app a symlink instead of a folder. */
  readonly appIsSymlink?: boolean;
  /** Add a symlink inside the app pointing outside it. */
  readonly escapingLink?: boolean;
  readonly currentBundleId?: string;
  readonly stagedBundleId?: string;
  readonly codesignFails?: boolean;
  readonly currentTeam?: string;
  readonly stagedTeam?: string;
  readonly spawnFails?: boolean;
  readonly dittoFails?: boolean;
  readonly detachFails?: boolean;
  readonly forceDetachFails?: boolean;
  /** Linux tarball: executable name inside the archive's top folder. */
  readonly tarExeName?: string;
  /** Linux tarball: whether to include the .sh wrapper. */
  readonly tarWrapper?: boolean;
  /** Windows: whether the fake PowerShell helper writes its ready marker (default) or never does. */
  readonly windowsHelper?: "ready" | "silent";
}

/** PID the fake Windows helper reports. */
export const FAKE_WINDOWS_HELPER_PID = 4711;

export interface FakeInPlaceDeps extends InPlaceUpdateDeps {
  readonly calls: Array<{ readonly file: string; readonly args: readonly string[] }>;
  readonly spawns: Array<{ readonly file: string; readonly args: readonly string[]; readonly env: NodeJS.ProcessEnv }>;
  readonly kills: number[];
}

async function writeFakeApp(appDir: string, options: FakeInPlaceOptions): Promise<void> {
  await mkdir(join(appDir, "Contents", "MacOS"), { recursive: true });
  await writeFile(join(appDir, "Contents", "Info.plist"), "<plist/>");
  await writeFile(join(appDir, "Contents", "MacOS", "GOAT 2"), "new-binary");
  await symlink("MacOS", join(appDir, "Contents", "Current"));
  if (options.escapingLink === true) await symlink("/etc", join(appDir, "Contents", "Escape"));
}

async function populate(dir: string, options: FakeInPlaceOptions): Promise<void> {
  const appName = options.appName ?? "GOAT 2 (Nightly).app";
  if (options.appIsSymlink === true) {
    await mkdir(join(dir, ".real"), { recursive: true });
    await writeFakeApp(join(dir, ".real", appName), options);
    await symlink(join(dir, ".real", appName), join(dir, appName));
  } else {
    await writeFakeApp(join(dir, appName), options);
  }
  for (const extra of options.extraApps ?? []) await writeFakeApp(join(dir, extra), options);
}

export function makeFakeInPlaceDeps(options: FakeInPlaceOptions = {}): FakeInPlaceDeps {
  const calls: FakeInPlaceDeps["calls"] = [];
  const spawns: FakeInPlaceDeps["spawns"] = [];
  const kills: number[] = [];
  const ok = (stdout = "", stderr = ""): ExecFileResult => ({ stdout, stderr });
  const isStaged = (path: string) => path.includes("/staging-");
  return {
    calls,
    spawns,
    kills,
    async execFile(file, args) {
      calls.push({ file, args: [...args] });
      const last = args[args.length - 1] ?? "";
      if (file === "hdiutil" && args[0] === "attach") {
        const mount = args[args.indexOf("-mountpoint") + 1] as string;
        await populate(mount, options);
        await symlink("/Applications", join(mount, "Applications"));
        return ok();
      }
      if (file === "hdiutil" && args[0] === "detach") {
        if (options.detachFails === true && !args.includes("-force")) throw new Error("resource busy");
        if (options.forceDetachFails === true && args.includes("-force")) throw new Error("resource busy");
        for (const name of await readdir(last)) await rm(join(last, name), { recursive: true, force: true });
        return ok();
      }
      if (file === "ditto") {
        if (options.dittoFails === true) throw new Error("ditto failed");
        if (args[0] === "-xk") {
          await populate(last, options);
          return ok();
        }
        await cp(args[0] as string, last, { recursive: true, verbatimSymlinks: true });
        return ok();
      }
      if (file === "plutil") {
        const id = isStaged(last)
          ? (options.stagedBundleId ?? "si.goat.goat2.nightly")
          : (options.currentBundleId ?? "si.goat.goat2.nightly");
        return ok(id + "\n");
      }
      if (file === "codesign" && args[0] === "--verify") {
        if (options.codesignFails === true) throw new Error("invalid signature");
        return ok();
      }
      if (file === "codesign" && args[0] === "-d") {
        const team = isStaged(last) ? options.stagedTeam : options.currentTeam;
        return ok("", "Identifier=x\nTeamIdentifier=" + (team ?? "not set") + "\n");
      }
      if (file === "tar") {
        const dest = args[args.indexOf("-C") + 1] as string;
        const top = join(dest, basename(args[1] as string, ".tar.gz"));
        const exe = options.tarExeName ?? "goat2-desktop-nightly";
        await mkdir(join(top, "resources"), { recursive: true });
        await writeFile(join(top, exe), "new-linux-binary", { mode: 0o755 });
        if (options.tarWrapper !== false) await writeFile(join(top, exe + ".sh"), "#!/bin/sh\n", { mode: 0o755 });
        if (options.escapingLink === true) await symlink("../../..", join(top, "up"));
        return ok();
      }
      throw new Error("unexpected program " + file);
    },
    async spawnDetached(file, args, env) {
      if (options.spawnFails === true) throw new Error("spawn EAGAIN");
      spawns.push({ file, args: [...args], env });
      const readyIndex = args.indexOf("-ReadyPath");
      if (readyIndex >= 0) {
        // The Windows helper proves it runs by writing its pid to the ready marker.
        if (options.windowsHelper !== "silent") await writeFile(args[readyIndex + 1] as string, String(FAKE_WINDOWS_HELPER_PID));
        return FAKE_WINDOWS_HELPER_PID;
      }
      return undefined;
    },
    killProcess(pid) {
      kills.push(pid);
    },
  };
}

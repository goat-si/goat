import { chmod, cp, mkdir, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import type { ExecFileResult, InPlaceUpdateDeps } from "../updates/applyVerifiedUpdate.ts";

/** Test double for the programs the in-place updater runs; records every call. */
export interface FakeAttachedImage {
  readonly imagePath: string;
  readonly mountPoint: string;
  /** Refuses every detach, forced too (a volume something keeps busy). */
  readonly stuck?: boolean;
}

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
  /** TeamIdentifier codesign reports (default TEAM123); null: "not set" (ad-hoc or unsigned). */
  readonly currentTeam?: string | null;
  readonly stagedTeam?: string | null;
  /** CFBundleShortVersionString of the staged app (default 1.2.0, the version the fixtures offer). */
  readonly stagedVersion?: string;
  /** The running app has no designated requirement codesign can print. */
  readonly noRequirement?: boolean;
  /** The staged app does not satisfy the running app's designated requirement. */
  readonly requirementFails?: boolean;
  readonly spawnFails?: boolean;
  readonly dittoFails?: boolean;
  readonly detachFails?: boolean;
  readonly forceDetachFails?: boolean;
  /** Linux tarball: executable name inside the archive's top folder. */
  readonly tarExeName?: string;
  /** Linux tarball: whether to include the .sh wrapper. */
  readonly tarWrapper?: boolean;
  /** Linux tarball: extract a group-writable tree, as tar does under umask 0002. */
  readonly tarGroupWritable?: boolean;
  /** Windows: whether the fake PowerShell helper writes its ready marker (default) or never does. */
  readonly windowsHelper?: "ready" | "silent";
  /** Windows: the pid the fake helper reports (default FAKE_WINDOWS_HELPER_PID). */
  readonly windowsHelperPid?: number;
  /** Windows: pre-quit Authenticode check answer (default: "valid"). */
  readonly windowsAuthenticodeResult?: string;
  /** Disk images already attached before the test runs (hdiutil info lists them). */
  readonly attached?: readonly FakeAttachedImage[];
  /** Holds every ditto call until it settles (an install caught in the middle of staging). */
  readonly dittoGate?: Promise<void>;
}

/** PID the fake Windows helper reports. */
export const FAKE_WINDOWS_HELPER_PID = 4711;

export interface FakeInPlaceDeps extends InPlaceUpdateDeps {
  readonly calls: Array<{ readonly file: string; readonly args: readonly string[] }>;
  readonly spawns: Array<{ readonly file: string; readonly args: readonly string[]; readonly env: NodeJS.ProcessEnv }>;
  readonly kills: number[];
  /** What hdiutil info reports as attached right now (attach adds, detach removes). */
  readonly attached: Array<{ readonly imagePath: string; readonly dev: string; readonly mountPoint: string; readonly stuck: boolean }>;
}

function xmlText(value: string): string {
  return value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}

/** The shape of real hdiutil info -plist output: the whole disk first, then the mounted slice. */
function hdiutilInfoPlist(attached: FakeInPlaceDeps["attached"]): string {
  const images = attached.map((image) =>
    [
      "<dict>",
      "<key>image-path</key><string>" + xmlText(image.imagePath) + "</string>",
      "<key>removable</key><true/>",
      "<key>system-entities</key><array>",
      "<dict><key>content-hint</key><string>GUID_partition_scheme</string><key>dev-entry</key><string>" + image.dev + "</string></dict>",
      "<dict><key>dev-entry</key><string>" + image.dev + "s1</string><key>mount-point</key><string>" + xmlText(image.mountPoint) + "</string></dict>",
      "</array>",
      "</dict>",
    ].join("\n"),
  );
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    "<dict><key>framework</key><string>683.160.3</string><key>images</key>",
    images.length === 0 ? "<array/>" : "<array>\n" + images.join("\n") + "\n</array>",
    "</dict>",
    "</plist>",
    "",
  ].join("\n");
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
  let nextDisk = 4;
  const attached: FakeInPlaceDeps["attached"] = (options.attached ?? []).map((image) => ({
    imagePath: image.imagePath,
    dev: "/dev/disk" + String(nextDisk++),
    mountPoint: image.mountPoint,
    stuck: image.stuck === true,
  }));
  const ok = (stdout = "", stderr = ""): ExecFileResult => ({ stdout, stderr });
  const isStaged = (path: string) => path.includes("/staging-");
  return {
    calls,
    spawns,
    kills,
    attached,
    async execFile(file, args) {
      calls.push({ file, args: [...args] });
      const last = args[args.length - 1] ?? "";
      if (file === "hdiutil" && args[0] === "info") return ok(hdiutilInfoPlist(attached));
      if (file === "hdiutil" && args[0] === "attach") {
        const mountPointIdx = args.indexOf("-mountpoint");
        const mountRandomIdx = args.indexOf("-mountrandom");
        const mount =
          mountPointIdx >= 0
            ? (args[mountPointIdx + 1] as string)
            : join(args[mountRandomIdx + 1] as string, "vol-" + String(nextDisk));
        await mkdir(mount, { recursive: true });
        await populate(mount, options);
        await symlink("/Applications", join(mount, "Applications"));
        const dev = "/dev/disk" + String(nextDisk++);
        attached.push({ imagePath: last, dev, mountPoint: mount, stuck: false });
        if (args.includes("-plist")) {
          return ok(
            [
              '<?xml version="1.0" encoding="UTF-8"?>',
              '<plist version="1.0"><dict><key>system-entities</key><array>',
              `<dict><key>dev-entry</key><string>${dev}</string></dict>`,
              `<dict><key>dev-entry</key><string>${dev}s1</string><key>mount-point</key><string>${xmlText(mount)}</string></dict>`,
              "</array></dict></plist>",
            ].join("\n"),
          );
        }
        return ok();
      }
      if (file === "hdiutil" && args[0] === "detach") {
        const index = attached.findIndex((image) => image.dev === last || image.mountPoint === last);
        const image = attached[index];
        if (image?.stuck === true) throw new Error("resource busy");
        if (options.detachFails === true && !args.includes("-force")) throw new Error("resource busy");
        if (options.forceDetachFails === true && args.includes("-force")) throw new Error("resource busy");
        const mountDir = image?.mountPoint ?? last;
        if (index >= 0) attached.splice(index, 1);
        for (const name of await readdir(mountDir).catch(() => [])) await rm(join(mountDir, name), { recursive: true, force: true });
        return ok();
      }
      if (file === "ditto") {
        if (options.dittoGate !== undefined) await options.dittoGate;
        if (options.dittoFails === true) throw new Error("ditto failed");
        if (args[0] === "-xk") {
          await populate(last, options);
          return ok();
        }
        await cp(args[0] as string, last, { recursive: true, verbatimSymlinks: true });
        return ok();
      }
      if (file === "plutil") {
        if (args.includes("CFBundleShortVersionString")) return ok((options.stagedVersion ?? "1.2.0") + "\n");
        const id = isStaged(last)
          ? (options.stagedBundleId ?? "si.goat.goat2.nightly")
          : (options.currentBundleId ?? "si.goat.goat2.nightly");
        return ok(id + "\n");
      }
      if (file === "codesign" && args[0] === "--verify") {
        if (options.codesignFails === true) throw new Error("invalid signature");
        if (options.requirementFails === true && args.some((arg) => arg.startsWith("-R="))) {
          throw new Error("code failed to satisfy specified code requirement(s)");
        }
        return ok();
      }
      if (file === "codesign" && args[0] === "-d" && args[1] === "-r-") {
        const team = isStaged(last) ? options.stagedTeam : options.currentTeam;
        const shown = team === undefined ? "TEAM123" : (team ?? "not set");
        const reqLine =
          options.noRequirement === true
            ? ""
            : 'designated => identifier "si.goat.goat2.nightly" and anchor apple generic and certificate leaf[subject.OU] = TEAM123\n';
        return ok("", `Executable=x\nIdentifier=x\nTeamIdentifier=${shown}\nCDHash=deadbeef0123456789abcdef\n${reqLine}`);
      }
      if (file === "codesign" && args[0] === "-d") {
        const team = isStaged(last) ? options.stagedTeam : options.currentTeam;
        const shown = team === undefined ? "TEAM123" : (team ?? "not set");
        return ok("", "Identifier=x\nTeamIdentifier=" + shown + "\nCDHash=deadbeef0123456789abcdef\n");
      }
      if (file.toLowerCase().endsWith("powershell.exe")) {
        return ok((options.windowsAuthenticodeResult ?? "valid") + "\n");
      }
      if (file === "xattr" || file === "cp") {
        throw new Error("unsupported in fake: " + file);
      }
      if (file === "tar") {
        if (args[0] === "-tzf") return ok("app/\napp/file\n");
        if (args[0] === "-tvzf") return ok("drwxr-xr-x app/\n-rwxr-xr-x app/file\n");
        const dest = args[args.indexOf("-C") + 1] as string;
        const top = join(dest, basename(args[1] as string, ".tar.gz"));
        const exe = options.tarExeName ?? "goat2-desktop-nightly";
        await mkdir(join(top, "resources"), { recursive: true });
        await writeFile(join(top, exe), "new-linux-binary", { mode: 0o755 });
        if (options.tarWrapper !== false) await writeFile(join(top, exe + ".sh"), "#!/bin/sh\n", { mode: 0o755 });
        if (options.escapingLink === true) await symlink("../../..", join(top, "up"));
        if (options.tarGroupWritable === true) {
          for (const dir of [top, join(top, "resources")]) await chmod(dir, 0o775);
          await writeFile(join(top, "resources", "app.asar"), "asar", { mode: 0o664 });
          await chmod(join(top, "resources", "app.asar"), 0o664);
          await chmod(join(top, exe), 0o775);
        }
        return ok();
      }
      throw new Error("unexpected program " + file);
    },
    async spawnDetached(file, args, env) {
      if (options.spawnFails === true) throw new Error("spawn EAGAIN");
      spawns.push({ file, args: [...args], env });
      const readyIndex = args.indexOf("-ReadyPath");
      if (readyIndex >= 0) {
        // The Windows helper reports its job (here: none) and, once GOAT wrote "go <pid>", proves it runs by writing
        // its pid to the ready marker (#5892).
        const pid = options.windowsHelperPid ?? FAKE_WINDOWS_HELPER_PID;
        if (options.windowsHelper === "silent") return pid;
        const readyPath = args[readyIndex + 1] as string;
        const goPath = args[args.indexOf("-GoPath") + 1] as string;
        await writeFile(readyPath, "job " + String(pid) + " none");
        void (async () => {
          const until = Date.now() + 5_000;
          while (Date.now() < until) {
            const go = await readFile(goPath, "utf8").catch(() => "");
            if (go === "go " + String(pid)) {
              await writeFile(readyPath, String(pid)).catch(() => undefined);
              return;
            }
            await new Promise((resolveDelay) => setTimeout(resolveDelay, 10));
          }
        })();
        return pid;
      }
      return undefined;
    },
    killProcess(pid) {
      kills.push(pid);
    },
  };
}

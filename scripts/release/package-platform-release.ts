#!/usr/bin/env node
// Packages GOAT 2 Linux (x64/arm64) and Windows (x64/arm64) release artifacts:
//   - Server core archive: goat2-host-linux-<arch>.tar.gz | goat2-host-windows-<arch>.zip: the four binaries plus
//     everything a headless host needs beside them (rt.requiredServerArchiveEntries): the engine
//     helper deploy tree (link-free), the pinned Node it runs on and herdr-core hc, from --server-runtime-dir
//     (scripts/release/fetch-server-runtime.ts). --host-only builds just this archive (fleet and dev builds).
//   - Desktop package:     GOAT-2-<channel>-<ver>-<sha12>-linux-<arch>.tar.gz
//                        | GOAT-2-<channel>-<ver>-<sha12>-win-<arch>-setup.exe
import { chmod, copyFile, cp, lstat, mkdir, mkdtemp, readdir, readFile, realpath, rename, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import {
  asarDistChunks,
  describePreparedCompileCache,
  prepareBundledCompileCache,
  type PreparedCompileCacheResult,
} from "../../apps/desktop/scripts/prepare-compile-cache.ts";
import { compileCacheVersionKey } from "../../apps/desktop/src/runtime/compileCache.ts";
import { desktopChannelIdentity } from "../../apps/desktop/src/app/desktopChannel.ts";
import { PRESERVED_EXTRA_CA_CERTS_ENV } from "../../apps/desktop/src/app/linuxSandboxProbe.ts";
import { stampWindowsExeIdentity, windowsExeIdentityIssues } from "../../apps/desktop/scripts/windows-exe-identity.ts";
import { readHostCrateVersion, resolveHostVersion, serializeBuildInfo } from "../../apps/desktop/scripts/write-build-info.ts";
import * as rt from "./release-types.ts";
import type { CommandRunner, CrossArch, CrossPlatform, ReleaseChannel, RuntimeManifest } from "./release-types.ts";
import { assertDesktopFuses, fuseDesktopExecutable } from "./desktop-fuses.ts";
import { inspectElfArch, inspectPeMachine } from "./verify-binary-format.ts";
import {
  buildWindowsNsisScript,
  buildWindowsUninstallCloseScript,
  collectWindowsUninstallInventory,
  WINDOWS_UNINSTALL_CLOSE_SCRIPT,
} from "./windows-nsis-script.ts";

export interface PackagePlatformReleaseOptions {
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly channel: ReleaseChannel;
  readonly version: string;
  readonly sha: string;
  readonly binDir: string;
  readonly outputDir: string;
  /** fetch-server-runtime.ts output: node/ and, where the target ships it, hc and herdr-core/. */
  readonly serverRuntimeDir: string;
  /** Verified pinned cua-driver directory (defaults to serverRuntimeDir when omitted). */
  readonly cuaDriverDir?: string;
  /** Opt-in Linux CUA bundling toggle (defaults to parseIncludeLinuxCuaEnv(), i.e. false unless GOAT2_BUNDLE_LINUX_CUA=1). */
  readonly includeLinuxCua?: boolean;
  /** Build only the server core archive (no Electron, web or desktop build needed). */
  readonly hostOnly?: boolean;
  readonly publicKeyFile?: string;
  readonly repoRoot?: string;
  readonly electronDist?: string;
  readonly branch?: string;
  readonly builtAt?: string;
  /**
   * GOAT2_BUILD_VERSION the binaries in binDir were built with (the release tag). Required for the desktop package:
   * build-info.json records it as hostVersion after finding it inside the bundled goat2-host.
   */
  readonly buildVersion?: string;
  /**
   * Windows desktop only: build the stage (app/) and installer.nsi in this empty folder and keep them after packaging,
   * so an opt-in signing step can Authenticode-sign the fused desktop exe in app/ and run makensis again
   * (scripts/release/windows-signing.ts rebuild-installer, docs/operations/windows-signpath.md). Keep the path short:
   * makensis cannot open paths over MAX_PATH.
   */
  readonly windowsStageDir?: string;
  /**
   * prepare: after the fuses are flipped, run the staged app once (GOAT2_WARM_COMPILE_CACHE=prepare) so the package
   * ships a prepared compile cache in resources/node-compile-cache (apps/desktop/scripts/prepare-compile-cache.ts);
   * skipped with a printed reason where the target does not run natively, and any failure stops packaging. The CLI
   * default; unset (tests with fake binaries) or skip ships none.
   */
  readonly compileCache?: "prepare" | "skip";
}

export interface PackagePlatformReleaseResult {
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly shortSha: string;
  readonly hostArchivePath: string;
  readonly desktopPackagePath: string | null;
  /** What the compile cache step did (null: not asked for, or no desktop package). */
  readonly compileCache: PreparedCompileCacheResult | null;
}

export function expectedBinariesForPlatform(platform: CrossPlatform): readonly string[] {
  return platform === "windows" ? rt.GOAT2_CLI_BINARIES.map((name) => `${name}.exe`) : [...rt.GOAT2_CLI_BINARIES];
}

async function assertRegularFile(filePath: string, label: string): Promise<void> {
  let info;
  try {
    info = await lstat(filePath);
  } catch {
    throw new Error(`Missing required file for ${label}: ${filePath}`);
  }
  if (info.isSymbolicLink() || !info.isFile()) {
    throw new Error(`Expected regular file (not symlink) for ${label}: ${filePath}`);
  }
}

async function assertPlatformBinaryArch(
  filePath: string,
  platform: CrossPlatform,
  arch: CrossArch,
  label: string,
): Promise<void> {
  if (platform === "linux") {
    const res = await inspectElfArch(filePath);
    if (!res.ok) throw new Error(`Invalid ELF binary for ${label}: ${res.error}`);
    if (res.arch !== arch) {
      throw new Error(`ELF architecture mismatch for ${label}: expected ${arch}, got ${res.arch}`);
    }
    return;
  }
  const res = await inspectPeMachine(filePath);
  if (!res.ok) throw new Error(`Invalid PE binary for ${label}: ${res.error}`);
  if (res.machine !== arch) {
    throw new Error(`PE architecture mismatch for ${label}: expected ${arch}, got ${res.machine}`);
  }
}

async function pathExists(targetPath: string): Promise<boolean> {
  try {
    await stat(targetPath);
    return true;
  } catch {
    return false;
  }
}

async function resolveElectronDistDir(repoRoot: string, override?: string): Promise<string> {
  if (override !== undefined) {
    const resolved = resolve(override);
    if (!(await pathExists(resolved))) {
      throw new Error(`Specified --electron-dist directory does not exist: ${resolved}`);
    }
    return resolved;
  }
  const candidates = [
    join(repoRoot, "apps", "desktop", "node_modules", "electron", "dist"),
    join(repoRoot, "node_modules", "electron", "dist"),
  ];
  for (const candidate of candidates) {
    if (await pathExists(candidate)) return candidate;
  }
  throw new Error(`Could not locate Electron dist/ directory under ${repoRoot}`);
}

function isPathInsideBoundary(targetPath: string, boundaryRoot: string): boolean {
  return targetPath === boundaryRoot || targetPath.startsWith(`${boundaryRoot}${sep}`);
}

export async function copyLinkFreeHelperTree(
  srcDir: string,
  destDir: string,
  boundaryRoot: string,
  label: string,
): Promise<void> {
  const canonicalBoundary = await realpath(boundaryRoot);
  const canonicalStart = await realpath(srcDir);
  if (!isPathInsideBoundary(canonicalStart, canonicalBoundary)) {
    throw new Error(`${label}: source directory escapes helper root: ${srcDir}`);
  }
  const walk = async (curSrc: string, curDest: string, inDotBin: boolean): Promise<void> => {
    await mkdir(curDest, { recursive: true });
    const entries = await readdir(curSrc, { withFileTypes: true });
    for (const entry of entries) {
      const srcPath = join(curSrc, entry.name);
      const destPath = join(curDest, entry.name);
      const rel = relative(canonicalBoundary, srcPath);
      if (entry.isSymbolicLink()) {
        let resolved: string;
        try {
          resolved = await realpath(srcPath);
        } catch {
          throw new Error(`${label}: broken symlink in Windows helper tree: ${rel}`);
        }
        if (!isPathInsideBoundary(resolved, canonicalBoundary)) {
          throw new Error(`${label}: symlink escape outside helper root in Windows helper tree: ${rel}`);
        }
        const targetInfo = await stat(resolved);
        // Reject package/directory symlinks (isolated pnpm store layouts) because dereferencing
        // them breaks Node sibling module resolution; helpers must be staged hoisted.
        if (!inDotBin || !targetInfo.isFile()) {
          throw new Error(
            `${label}: helper deploy must be link-free (stage with GOAT2_HELPER_NODE_LINKER=hoisted); found symlink: ${rel}`,
          );
        }
        await copyFile(resolved, destPath);
      } else if (entry.isDirectory()) {
        await walk(srcPath, destPath, inDotBin || entry.name === ".bin");
      } else if (entry.isFile()) {
        await copyFile(srcPath, destPath);
      } else {
        throw new Error(`${label}: unsupported entry type in Windows helper tree: ${rel}`);
      }
    }
  };
  await walk(srcDir, destDir, basename(srcDir) === ".bin");
}

async function copyHelperDeploy(
  srcDir: string,
  destDir: string,
  label: string,
  requireLinkFree: boolean,
): Promise<void> {
  if (!(await pathExists(srcDir))) {
    throw new Error(`Missing staged ${label} directory: ${srcDir}`);
  }
  await mkdir(destDir, { recursive: true });
  await assertRegularFile(join(srcDir, "package.json"), `${label}/package.json`);
  await copyFile(join(srcDir, "package.json"), join(destDir, "package.json"));
  for (const sub of ["dist", "node_modules"] as const) {
    const srcSub = join(srcDir, sub);
    if (!(await pathExists(srcSub))) {
      throw new Error(`Missing ${label}/${sub}: ${srcSub}`);
    }
    if (requireLinkFree) {
      await copyLinkFreeHelperTree(srcSub, join(destDir, sub), srcDir, label);
    } else {
      await cp(srcSub, join(destDir, sub), { recursive: true, verbatimSymlinks: true });
    }
  }
}

/** Copies the staged native speech engine (scripts/stage-speech-engine.sh) link-free, after checking its contract and library. */
async function copySpeechEngineDeploy(srcDir: string, destDir: string, platform: rt.ReleasePlatform): Promise<void> {
  if (!(await pathExists(srcDir))) {
    throw new Error(`Missing staged speech engine directory: ${srcDir}`);
  }
  await assertRegularFile(join(srcDir, "contract.json"), `${rt.SPEECH_ENGINE_DIR}/contract.json`);
  await assertRegularFile(join(srcDir, rt.speechEngineLibrary(platform)), `${rt.SPEECH_ENGINE_DIR}/${rt.speechEngineLibrary(platform)}`);
  await copyLinkFreeHelperTree(srcDir, destDir, srcDir, rt.SPEECH_ENGINE_DIR);
}

/** Writes the retired speech helper stand-ins (rt.LEGACY_SPEECH_HELPER_ENTRIES) into a server archive stage. */
export async function writeLegacySpeechHelperStandIns(stageDir: string): Promise<void> {
  const root = join(stageDir, "speech-helper");
  await mkdir(join(root, "dist"), { recursive: true });
  await mkdir(join(root, "node_modules"), { recursive: true });
  await writeFile(join(root, "package.json"), '{ "name": "@goat2/speech-helper-retired", "private": true }\n');
  // A file inside keeps the folder through zip tools that drop empty folders (the old updater requires the folder).
  await writeFile(join(root, "node_modules", ".retired"), "speech runs in goat2-host --speech-worker\n");
  await writeFile(
    join(root, "dist", "main.js"),
    "// Retired: speech runs in goat2-host --speech-worker. This file only lets hosts from before that accept this update.\n" +
      "process.stderr.write('the speech helper is retired; this host uses goat2-host --speech-worker\\n');\nprocess.exit(1);\n",
  );
}

/** Writes inert entries required by updaters from before Step 6B. */
export async function writeLegacyForgeHelperStandIns(stageDir: string): Promise<void> {
  const root = join(stageDir, "forge-helper");
  await mkdir(join(root, "dist"), { recursive: true });
  await mkdir(join(root, "node_modules"), { recursive: true });
  await writeFile(join(root, "package.json"), '{ "name": "@goat2/forge-helper-retired", "private": true }\n');
  await writeFile(join(root, "node_modules", ".retired"), "forge operations run in goat2-host\n");
  await writeFile(join(root, "dist", "main.js"), "process.stderr.write('the forge helper is retired\\n');\nprocess.exit(1);\n");
}

/** Writes the retired browser helper stand-ins required by pre-NE-3 updaters. */
export async function writeLegacyBrowserHelperStandIns(stageDir: string): Promise<void> {
  const root = join(stageDir, "browser-helper");
  await mkdir(join(root, "dist"), { recursive: true });
  await mkdir(join(root, "node_modules"), { recursive: true });
  await writeFile(join(root, "package.json"), '{ "name": "@goat2/browser-helper-retired", "private": true }\n');
  // A file inside keeps the folder through zip tools that drop empty folders.
  await writeFile(join(root, "node_modules", ".retired"), "browser operations run in goat2-host\n");
  await writeFile(join(root, "dist", "main.js"), "process.stderr.write('the browser helper is retired\\n');\nprocess.exit(1);\n");
}

/** Writes the retired engine helper stand-ins required by pre-EH-2 updaters. */
export async function writeLegacyEngineHelperStandIns(stageDir: string): Promise<void> {
  const root = join(stageDir, "engine-helper");
  await mkdir(join(root, "dist"), { recursive: true });
  await mkdir(join(root, "node_modules"), { recursive: true });
  await writeFile(join(root, "package.json"), '{ "name": "@goat2/engine-helper-retired", "private": true }\n');
  // A file inside keeps the folder through zip tools that drop empty folders.
  await writeFile(join(root, "node_modules", ".retired"), "engine operations run in goat2-host\n");
  await writeFile(join(root, "dist", "main.js"), "process.stderr.write('the engine helper is retired\\n');\nprocess.exit(1);\n");
}

export {
  buildWindowsNsisScript,
  collectWindowsUninstallInventory,
  WINDOWS_UPDATE_FOLDER_MARKER,
  WINDOWS_UPDATE_FOLDER_MARKER_TEXT,
  type WindowsUninstallInventory,
} from "./windows-nsis-script.ts";

/** The Linux desktop executable, and the base name of its .desktop file. */
export function linuxDesktopExeName(channel: ReleaseChannel): string {
  return channel === "nightly" ? "goat2-desktop-nightly" : "goat2-desktop";
}

export function linuxDesktopWrapperName(channel: ReleaseChannel): string {
  return channel === "nightly" ? "goat2-desktop-nightly.sh" : "goat2-desktop.sh";
}

export function buildLinuxDesktopWrapper(exeName: string): string {
  return [
    "#!/usr/bin/env sh",
    // Electron's node-options fuse removes NODE_EXTRA_CA_CERTS before the app runs; DesktopShellEnvironment.ts reads this name.
    'if [ -n "${NODE_EXTRA_CA_CERTS:-}" ]; then',
    `  export ${PRESERVED_EXTRA_CA_CERTS_ENV}="$NODE_EXTRA_CA_CERTS"`,
    'fi',
    'script="$0"',
    'while [ -L "$script" ]; do',
    '  dir=$(CDPATH= cd "$(dirname "$script")" && pwd)',
    '  target=$(readlink "$script")',
    '  case "$target" in /*) script="$target" ;; *) script="$dir/$target" ;; esac',
    "done",
    'dir=$(CDPATH= cd "$(dirname "$script")" && pwd) || exit 1',
    'if command -v ldd >/dev/null 2>&1; then',
    `  missing=$(LC_ALL=C ldd "$dir/${exeName}" 2>/dev/null | awk '$2 == "=>" && $3 == "not" && $4 == "found" { print $1 }' | sort -u)`,
    '  if [ -n "$missing" ]; then',
    "    printf 'GOAT 2: Missing Linux runtime libraries:\\n%s\\n' \"$missing\" >&2",
    '    echo "Install the runtime packages for your Ubuntu version: https://github.com/goat-si/goat/blob/goat2/docs/RELEASE.md#start-the-linux-desktop" >&2',
    '    exit 127',
    '  fi',
    'fi',
    'helper="$dir/chrome-sandbox"',
    // Match GOAT 1's helper check. Probe as the invoking user because sysctls alone miss per-process restrictions.
    // The app shows a start with --no-sandbox in Settings (apps/desktop/src/app/linuxSandboxProbe.ts).
    // On a nosuid mount the helper cannot become root and Chromium aborts, so it counts as not configured there.
    'if ! { [ -f "$helper" ] && [ -x "$helper" ] && [ "$(stat -Lc %u:%a -- "$helper" 2>/dev/null)" = 0:4755 ] &&',
    '    case ",$(findmnt -no OPTIONS -T "$helper" 2>/dev/null)," in *,nosuid,*) false ;; esac; }; then',
    '  if command -v unshare >/dev/null && ! unshare --user --map-root-user /bin/true 2>/dev/null; then',
    '    echo "GOAT 2: chrome-sandbox is not configured and user namespaces are restricted. Starting Electron with --no-sandbox." >&2',
    '    set -- --no-sandbox "$@"',
    '  fi',
    'fi',
    `exec "$dir/${exeName}" "$@"`,
    "",
  ].join("\n");
}

export function buildLinuxDesktopEntry(params: {
  readonly appName: string;
  readonly exeName: string;
  readonly channel: ReleaseChannel;
}): string {
  const wrapperName = linuxDesktopWrapperName(params.channel);
  // Match desktopChannel.ts `runtimeAppName` (passed to `app.setName`) and `scheme` so GNOME/KDE
  // associate notifications, windows, and xdg-open deep links with this desktop entry.
  const runtimeAppName = params.channel === "nightly" ? "GOAT 2 Nightly" : "GOAT 2";
  const scheme = params.channel === "nightly" ? "goat2-nightly" : "goat2";
  return [
    `# Extract the tarball and add its directory to PATH, or replace Exec=/TryExec= with the full path to ${wrapperName}.`,
    "[Desktop Entry]",
    "Type=Application",
    `Name=${params.appName}`,
    "Comment=GOAT 2 Desktop",
    `Exec=${wrapperName} %U`,
    `TryExec=${wrapperName}`,
    "Icon=icon",
    "Terminal=false",
    "Categories=Development;Utility;",
    `MimeType=x-scheme-handler/${scheme};`,
    `StartupWMClass=${runtimeAppName}`,
    "X-GNOME-UsesNotifications=true",
    `X-GOAT2-Binary=${params.exeName}`,
    `X-GOAT2-Channel=${params.channel}`,
    "",
  ].join("\n");
}

async function assertNoSymlinks(root: string, label: string): Promise<void> {
  const walk = async (dir: string): Promise<void> => {
    for (const entry of await readdir(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isSymbolicLink()) throw new Error(`${label} contains a symlink: ${relative(root, full)}`);
      if (entry.isDirectory()) await walk(full);
    }
  };
  await walk(root);
}

/** Stages verified pinned cua-driver binaries and companions into `destDir` (server root or desktop resources/bin). */
async function stageCuaDriverPieces(
  destDir: string,
  options: {
    readonly platform: CrossPlatform;
    readonly arch: CrossArch;
    readonly cuaDriverDir: string;
    readonly labelPrefix: string;
    readonly includeLinuxCua?: boolean;
  },
): Promise<void> {
  const cuaOptions = { includeLinuxCua: options.includeLinuxCua ?? rt.parseIncludeLinuxCuaEnv() };
  const entries = rt.serverCuaDriverEntries(options.platform, cuaOptions);
  if (entries.length === 0) return; // not a CUA_DRIVER_BUNDLE_PLATFORMS target (server-archive-layout.ts)
  const srcRoot = resolve(options.cuaDriverDir);
  if (!(await pathExists(srcRoot))) throw new Error(`Missing --cua-driver-dir: ${srcRoot}`);
  const binaries = new Set(rt.serverCuaDriverBinaries(options.platform, cuaOptions));
  for (const rel of entries) {
    const src = join(srcRoot, rel);
    await assertRegularFile(src, `${options.labelPrefix} ${rel}`);
    const dest = join(destDir, rel);
    await mkdir(dirname(dest), { recursive: true });
    await copyFile(src, dest);
    if (binaries.has(rel)) {
      await assertPlatformBinaryArch(dest, options.platform, options.arch, `${options.labelPrefix} ${rel}`);
      if (options.platform === "linux") await chmod(dest, 0o755);
    } else if (options.platform === "linux" && rel === "wayland-helper/install.sh") {
      await chmod(dest, 0o755);
    }
  }
}

/** Copies the helpers and the runtime into the server archive stage and checks every required entry is there. */
async function stageServerPieces(
  stageDir: string,
  options: {
    readonly platform: CrossPlatform;
    readonly arch: CrossArch;
    readonly repoRoot: string;
    readonly serverRuntimeDir: string;
    readonly cuaDriverDir?: string;
    readonly includeLinuxCua?: boolean;
  },
): Promise<void> {
  for (const helper of rt.serverHelpersForTarget(options.platform, options.arch)) {
    await copyHelperDeploy(join(options.repoRoot, "build", `${helper}-deploy`), join(stageDir, helper), helper, true);
  }
  if (rt.speechEngineForTarget(options.platform, options.arch)) {
    await copySpeechEngineDeploy(join(options.repoRoot, "build", "speech-engine-deploy"), join(stageDir, rt.SPEECH_ENGINE_DIR), options.platform);
  }
  if (rt.speechEngineForTarget(options.platform, options.arch)) await writeLegacySpeechHelperStandIns(stageDir);
  await writeLegacyBrowserHelperStandIns(stageDir);
  await writeLegacyEngineHelperStandIns(stageDir);
  await writeLegacyForgeHelperStandIns(stageDir);
  const runtimeDir = resolve(options.serverRuntimeDir);
  if (!(await pathExists(runtimeDir))) throw new Error(`Missing --server-runtime-dir: ${runtimeDir}`);
  await copyLinkFreeHelperTree(join(runtimeDir, "node"), join(stageDir, "node"), runtimeDir, "server runtime node");
  const nodeRel = rt.serverNodeRelPath(options.platform);
  await assertPlatformBinaryArch(join(stageDir, nodeRel), options.platform, options.arch, `server runtime ${nodeRel}`);
  if (options.platform === "linux") await chmod(join(stageDir, nodeRel), 0o755);

  const ortRel = rt.serverOrtRelPath(options.platform);
  if (ortRel !== null) {
    const ortSrc = join(runtimeDir, ortRel);
    await assertRegularFile(ortSrc, `ONNX Runtime ${ortRel}`);
    const ortDest = join(stageDir, ortRel);
    await copyFile(ortSrc, ortDest);
    await assertPlatformBinaryArch(ortDest, options.platform, options.arch, `server runtime ${ortRel}`);
    if (options.platform === "linux") await chmod(ortDest, 0o755);
  }

  const hcRel = rt.serverHcRelPath(options.platform);
  const hcSrc = join(runtimeDir, hcRel);
  await assertRegularFile(hcSrc, `herdr-core ${hcRel}`);
  const hcDest = join(stageDir, hcRel);
  await copyFile(hcSrc, hcDest);
  // Windows herdr-core 0.1.22 ships x64 only (runs natively on win-x64 and via Windows 11 ARM64 emulation).
  const hcExpectedArch: CrossArch = options.platform === "windows" ? "x64" : options.arch;
  await assertPlatformBinaryArch(hcDest, options.platform, hcExpectedArch, `server runtime ${hcRel}`);
  if (options.platform === "linux") await chmod(hcDest, 0o755);
  await copyLinkFreeHelperTree(join(runtimeDir, "herdr-core"), join(stageDir, "herdr-core"), runtimeDir, "server runtime herdr-core");
  if (options.platform === "windows") {
    await copyLinkFreeHelperTree(join(runtimeDir, "conpty"), join(stageDir, "conpty"), runtimeDir, "server runtime conpty");
  }
  const cuaOptions = { includeLinuxCua: options.includeLinuxCua ?? rt.parseIncludeLinuxCuaEnv() };
  await stageCuaDriverPieces(stageDir, {
    platform: options.platform,
    arch: options.arch,
    cuaDriverDir: options.cuaDriverDir ?? options.serverRuntimeDir,
    labelPrefix: "server runtime cua-driver",
    includeLinuxCua: cuaOptions.includeLinuxCua,
  });
  for (const rel of rt.releaseServerArchiveEntries(options.platform, options.arch, cuaOptions)) {
    let info;
    try {
      info = await lstat(join(stageDir, rel));
    } catch {
      throw new Error(`server archive is missing ${rel}`);
    }
    if (info.isSymbolicLink() || (rel.endsWith("/") ? !info.isDirectory() : !info.isFile())) {
      throw new Error(`server archive entry ${rel} has the wrong type`);
    }
  }
  await assertNoSymlinks(stageDir, "server archive");
}

async function buildPlatformHostArchive(
  options: {
    readonly platform: CrossPlatform;
    readonly arch: CrossArch;
    readonly channel: ReleaseChannel;
    readonly version: string;
    readonly sha: string;
    readonly binDir: string;
    readonly repoRoot: string;
    readonly outputDir: string;
    readonly serverRuntimeDir: string;
    readonly cuaDriverDir?: string;
    readonly includeLinuxCua?: boolean;
    /** Normalized Ed25519 release public key (the desktop bundle's), shipped beside goat2-host. */
    readonly releasePublicKeyPem: string | undefined;
  },
  runner: CommandRunner,
): Promise<string> {
  const stem = rt.cliArchiveStem(options.platform, options.arch);
  const archiveName = rt.cliArchiveFileName(options.platform, options.arch);
  const archivePath = join(options.outputDir, archiveName);
  const expectedBins = expectedBinariesForPlatform(options.platform);

  const tempParent = await mkdtemp(join(tmpdir(), `goat2-${options.platform}-host-`));
  try {
    const stageDir = join(tempParent, stem);
    await mkdir(stageDir, { recursive: true });

    for (const binaryName of expectedBins) {
      const srcPath = join(options.binDir, binaryName);
      await assertRegularFile(srcPath, `host binary ${binaryName}`);
      await assertPlatformBinaryArch(srcPath, options.platform, options.arch, `host binary ${binaryName}`);
      const destPath = join(stageDir, binaryName);
      await copyFile(srcPath, destPath);
      if (options.platform === "linux") {
        await chmod(destPath, 0o755);
      }
    }
    // The Pen 2 nodes (scripts/release/build-pen.sh and build-pen-rust.sh write them into --bin-dir beside the Rust
    // binaries); goat2-host finds the selected one beside itself before PATH, so a server install runs the nodes this
    // release was built with.
    const penRels = rt.serverPenRelPaths(options.platform);
    for (const penRel of penRels) {
      const penSrc = join(options.binDir, penRel);
      const builder = penRel === rt.serverPenRelPath(options.platform) ? "build-pen.sh" : "build-pen-rust.sh";
      await assertRegularFile(penSrc, `Pen 2 node ${penRel} (build it with scripts/release/${builder})`);
      await assertPlatformBinaryArch(penSrc, options.platform, options.arch, `Pen 2 node ${penRel}`);
      await copyFile(penSrc, join(stageDir, penRel));
      if (options.platform === "linux") await chmod(join(stageDir, penRel), 0o755);
    }
    const sandboxRels = rt.serverSandboxRelPaths(options.platform);
    for (const rel of sandboxRels) {
      const src = join(options.binDir, rel);
      await assertRegularFile(src, `sandbox launcher ${rel} (build it with cargo build --release -p goat2-sandbox)`);
      await assertPlatformBinaryArch(src, options.platform, options.arch, `sandbox launcher ${rel}`);
      await copyFile(src, join(stageDir, rel));
      await chmod(join(stageDir, rel), 0o755);
    }

    for (const legalFile of ["LICENSE", "NOTICE"] as const) {
      const srcLegal = join(options.repoRoot, legalFile);
      await assertRegularFile(srcLegal, legalFile);
      await copyFile(srcLegal, join(stageDir, legalFile));
    }

    const runtimeManifest: RuntimeManifest = {
      schemaVersion: 1,
      version: options.version,
      channel: options.channel,
      commit: options.sha,
      platform: options.platform,
      arch: options.arch,
      binaries: [...expectedBins, ...penRels, ...sandboxRels],
    };
    await writeFile(
      join(stageDir, "runtime-manifest.json"),
      `${JSON.stringify(runtimeManifest, null, 2)}\n`,
      "utf8",
    );
    // The host's updater checks SHA256SUMS.sig with this key (the desktop app ships the same one in resources/).
    if (options.releasePublicKeyPem === undefined) {
      throw new Error(
        "The server archive needs the release public key: pass --public-key-file (or add apps/desktop/resources/release-public-key.pem).",
      );
    }
    await writeFile(join(stageDir, "release-public-key.pem"), `${options.releasePublicKeyPem}\n`, "utf8");

    await stageServerPieces(stageDir, options);

    const dsyms = await rt.findDsymEntries(stageDir);
    if (dsyms.length > 0) {
      throw new Error(`Host staging directory contains forbidden .dSYM entries: ${dsyms.join(", ")}`);
    }

    await mkdir(options.outputDir, { recursive: true });
    await rm(archivePath, { force: true });
    if (options.platform === "linux") {
      await rt.requireCommand(runner, "tar", ["-czf", archivePath, "-C", tempParent, stem], {
        env: { COPYFILE_DISABLE: "1" },
      });
    } else {
      await rt.requireCommand(
        runner,
        "pwsh",
        [
          "-NoProfile",
          "-NonInteractive",
          "-Command",
          "Compress-Archive -LiteralPath $env:GOAT2_ZIP_SRC -DestinationPath $env:GOAT2_ZIP_DST -Force",
        ],
        { env: { GOAT2_ZIP_SRC: stageDir, GOAT2_ZIP_DST: archivePath } },
      );
    }
    return archivePath;
  } finally {
    await rm(tempParent, { recursive: true, force: true });
  }
}

export async function packagePlatformRelease(
  options: PackagePlatformReleaseOptions,
  runner: CommandRunner = rt.defaultCommandRunner,
): Promise<PackagePlatformReleaseResult> {
  const platform = rt.validateCrossPlatform(options.platform);
  const arch = rt.validateCrossArch(options.arch);
  if (options.windowsStageDir !== undefined && (platform !== "windows" || options.hostOnly === true)) {
    throw new Error("--windows-stage-dir is only for a Windows desktop package");
  }
  const version = rt.validateVersionForChannel(options.version, options.channel);
  const sha = rt.validateFullSha(options.sha);
  const shortSha = rt.shortShaOf(sha);

  const binDir = resolve(options.binDir);
  const outputDir = resolve(options.outputDir);
  const defaultRepoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
  const repoRoot = resolve(options.repoRoot ?? defaultRepoRoot);
  const builtAt = options.builtAt ?? new Date().toISOString();
  const branch = options.branch ?? "goat2";
  if (options.hostOnly !== true && (options.buildVersion === undefined || options.buildVersion === "")) {
    throw new Error("the desktop package needs --build-version (the GOAT2_BUILD_VERSION goat2-host was built with)");
  }

  const defaultPubKey = join(repoRoot, "apps", "desktop", "resources", "release-public-key.pem");
  const pubKeySrc =
    options.publicKeyFile !== undefined
      ? resolve(options.publicKeyFile)
      : (await pathExists(defaultPubKey))
        ? defaultPubKey
        : undefined;
  const releasePublicKeyPem =
    pubKeySrc === undefined ? undefined : rt.normalizeEd25519PublicKeyPem(await readFile(pubKeySrc, "utf8"));

  const includeLinuxCua = options.includeLinuxCua ?? rt.parseIncludeLinuxCuaEnv();
  const hostArchivePath = await buildPlatformHostArchive(
    {
      platform, arch, channel: options.channel, version, sha, binDir, repoRoot, outputDir,
      serverRuntimeDir: options.serverRuntimeDir,
      ...(options.cuaDriverDir !== undefined ? { cuaDriverDir: options.cuaDriverDir } : {}),
      includeLinuxCua,
      releasePublicKeyPem,
    },
    runner,
  );
  if (options.hostOnly === true) return { platform, arch, shortSha, hostArchivePath, desktopPackagePath: null, compileCache: null };

  const electronDistDir = await resolveElectronDistDir(repoRoot, options.electronDist);
  const desktopFileName = rt.desktopPackageFileName(options.channel, version, shortSha, platform, arch);
  const desktopPackagePath = join(outputDir, desktopFileName);
  const appName = desktopChannelIdentity(options.channel).displayName;
  const expectedBins = expectedBinariesForPlatform(platform);
  const keptStageRoot = await prepareWindowsStageDir(options.windowsStageDir);

  const workDir = await mkdtemp(join(tmpdir(), `goat2-${platform}-desktop-`));
  try {
    const desktopStem = basename(desktopFileName, ".tar.gz");
    // Windows: NSIS copies the folder's contents, so its name never ships. Keep it short: makensis cannot open
    // paths over MAX_PATH (260) and helper node_modules files sit ~120 characters below it.
    const appDir = join(keptStageRoot ?? join(workDir, "stage"), platform === "windows" ? "app" : desktopStem);
    await mkdir(dirname(appDir), { recursive: true });
    await cp(electronDistDir, appDir, { recursive: true, verbatimSymlinks: true });

    const resourcesDir = join(appDir, "resources");
    await mkdir(resourcesDir, { recursive: true });
    await rm(join(resourcesDir, "default_app.asar"), { force: true });

    // Stage app.asar contents matching apps/desktop layout.
    const asarStage = join(workDir, "app-stage");
    await mkdir(asarStage, { recursive: true });
    const iconSrc = join(repoRoot, "assets", "goat2", "goat2-512.png");
    if (await pathExists(iconSrc)) {
      await copyFile(iconSrc, join(asarStage, "icon.png"));
    }
    const desktopDist = join(repoRoot, "apps", "desktop", "dist");
    const webDist = join(repoRoot, "apps", "web", "dist");
    if (!(await pathExists(desktopDist))) throw new Error(`Missing apps/desktop/dist: ${desktopDist}`);
    if (!(await pathExists(webDist))) throw new Error(`Missing apps/web/dist: ${webDist}`);
    await cp(desktopDist, join(asarStage, "dist"), { recursive: true });
    await cp(webDist, join(asarStage, "web"), { recursive: true });

    await writeFile(
      join(asarStage, "package.json"),
      `${JSON.stringify(
        {
          name: `goat2-${options.channel}`,
          productName: appName,
          version,
          type: "module",
          main: "dist/main.js",
          // Electron names the app's Linux identity after this (the notification desktop-entry hint, the Wayland
          // app_id, the X11 WM_CLASS and the launcher badge); it must match the .desktop file the tarball ships.
          ...(platform === "linux" ? { desktopName: `${linuxDesktopExeName(options.channel)}.desktop` } : {}),
        },
        null,
        2,
      )}\n`,
      "utf8",
    );
    // Cross-compiled: goat2-host cannot run here, so the tag it reports is found inside the binary (write-build-info.ts).
    const hostVersion = resolveHostVersion(
      join(binDir, platform === "windows" ? "goat2-host.exe" : "goat2-host"),
      { buildVersion: options.buildVersion, buildCommit: sha, crateVersion: readHostCrateVersion(repoRoot) },
      "scan",
    );
    await writeFile(
      join(asarStage, "build-info.json"),
      serializeBuildInfo({
        commit: shortSha, sha, branch, dirty: false, builtAt, inspect: false, channel: options.channel, hostVersion,
      }),
      "utf8",
    );

    const packAsarScript = join(repoRoot, "apps", "desktop", "scripts", "pack-app-asar.ts");
    await rt.requireCommand(runner, process.execPath, [packAsarScript, asarStage, join(resourcesDir, "app.asar")]);

    const resBinDir = join(resourcesDir, "bin");
    await mkdir(resBinDir, { recursive: true });
    for (const binaryName of expectedBins) {
      const srcBin = join(binDir, binaryName);
      await assertRegularFile(srcBin, `desktop resource binary ${binaryName}`);
      const destBin = join(resBinDir, binaryName);
      await copyFile(srcBin, destBin);
      if (platform === "linux") await chmod(destBin, 0o755);
    }

    const runtimeDir = resolve(options.serverRuntimeDir);
    // No Node runtime in the desktop app: no Node helper ships since forge Step 6B and Node Exit EH-2
    // (scripts/verify-electron-fuses.ts BUNDLED_NODE_HELPERS), and nothing in the app or its host starts one. The
    // server archive above keeps its own Node.
    const ortRel = rt.serverOrtRelPath(platform);
    if (ortRel !== null) {
      const ortSrc = join(runtimeDir, ortRel);
      await assertRegularFile(ortSrc, `desktop resource ${ortRel}`);
      const ortDest = join(resBinDir, ortRel);
      await copyFile(ortSrc, ortDest);
      await assertPlatformBinaryArch(ortDest, platform, arch, `desktop resource ${ortRel}`);
      if (platform === "linux") await chmod(ortDest, 0o755);
    }
    const hcRel = rt.serverHcRelPath(platform);
    const hcSrc = join(runtimeDir, hcRel);
    await assertRegularFile(hcSrc, `desktop resource ${hcRel}`);
    const hcDest = join(resBinDir, hcRel);
    await copyFile(hcSrc, hcDest);
    await assertPlatformBinaryArch(hcDest, platform, platform === "windows" ? "x64" : arch, `desktop resource ${hcRel}`);
    if (platform === "linux") await chmod(hcDest, 0o755);
    // The Pen 2 nodes (Go goat2-pen and Rust goat2-pen-rust), in the folder of the goat2-host the app launches
    // (apps/desktop/src/main.ts resolves <resources>/bin/goat2-host), where goat2-host looks for the selected one first.
    // scripts/release/build-pen.sh and build-pen-rust.sh write them into --bin-dir beside the Rust binaries. The NSIS
    // uninstall list is built from this staged tree, so they are removed too.
    for (const penName of rt.serverPenRelPaths(platform)) {
      const penSrc = join(binDir, penName);
      await assertRegularFile(penSrc, `desktop resource ${penName}`);
      const penDest = join(resBinDir, penName);
      await copyFile(penSrc, penDest);
      await assertPlatformBinaryArch(penDest, platform, arch, `desktop resource ${penName}`);
      if (platform === "linux") await chmod(penDest, 0o755);
    }
    for (const rel of rt.serverSandboxRelPaths(platform)) {
      const src = join(binDir, rel);
      await assertRegularFile(src, `desktop resource ${rel}`);
      const dest = join(resBinDir, rel);
      await copyFile(src, dest);
      await assertPlatformBinaryArch(dest, platform, arch, `desktop resource ${rel}`);
      await chmod(dest, 0o755);
    }
    await copyLinkFreeHelperTree(join(runtimeDir, "herdr-core"), join(resourcesDir, "herdr-core"), runtimeDir, "desktop herdr-core");
    if (platform === "windows") {
      await copyLinkFreeHelperTree(join(runtimeDir, "conpty"), join(resBinDir, "conpty"), runtimeDir, "desktop conpty");
    }
    await stageCuaDriverPieces(resBinDir, {
      platform,
      arch,
      cuaDriverDir: options.cuaDriverDir ?? options.serverRuntimeDir,
      labelPrefix: "desktop resource cua-driver",
      includeLinuxCua,
    });

    for (const helper of rt.serverHelpersForTarget(platform, arch)) {
      await copyHelperDeploy(
        join(repoRoot, "build", `${helper}-deploy`),
        join(resourcesDir, helper),
        helper,
        true,
      );
    }
    // Beside resources/bin/goat2-host, where the host looks for it (goat2-host --speech-worker).
    if (rt.speechEngineForTarget(platform, arch)) {
      await copySpeechEngineDeploy(join(repoRoot, "build", "speech-engine-deploy"), join(resBinDir, rt.SPEECH_ENGINE_DIR), platform);
    }

    if (releasePublicKeyPem !== undefined) {
      await writeFile(join(resourcesDir, "release-public-key.pem"), `${releasePublicKeyPem}\n`, "utf8");
    }

    const dsyms = await rt.findDsymEntries(appDir);
    if (dsyms.length > 0) {
      throw new Error(`Desktop staging directory contains forbidden .dSYM entries: ${dsyms.join(", ")}`);
    }

    await mkdir(outputDir, { recursive: true });
    await rm(desktopPackagePath, { force: true });

    // Runs the fused staged app (a normal Electron main process; RunAsNode stays off) before tar or NSIS packs the
    // folder, so the Windows uninstall list includes the cache files.
    let compileCache: PreparedCompileCacheResult | null = null;
    const prepareCompileCache = async (exeName: string): Promise<void> => {
      if (options.compileCache !== "prepare") return;
      // The chunks the app loads are the ones packed into app.asar (pack-app-asar.ts leaves test files and ._* out).
      const asar = await asarDistChunks(join(resourcesDir, "app.asar"));
      if (asar.status !== "chunks") throw new Error(`${desktopFileName}: no lazy chunks to prepare in app.asar (${asar.status === "error" ? asar.message : asar.status})`);
      compileCache = await prepareBundledCompileCache({
        platform: platform === "windows" ? "win32" : "linux",
        arch,
        appPath: appDir,
        exeName,
        versionKey: compileCacheVersionKey(version, shortSha),
        chunks: asar.chunks,
        electronVersion: (await readFile(join(electronDistDir, "version"), "utf8")).trim(),
      });
      process.stdout.write(`${desktopFileName}: ${describePreparedCompileCache(compileCache)}\n`);
    };

    if (platform === "linux") {
      const linuxExe = linuxDesktopExeName(options.channel);
      const electronBin = join(appDir, "electron");
      await assertRegularFile(electronBin, "Electron Linux executable");
      await assertPlatformBinaryArch(electronBin, "linux", arch, "Electron Linux executable");
      await rename(electronBin, join(appDir, linuxExe));
      await chmod(join(appDir, linuxExe), 0o755);
      // Same fuse policy as the macOS app (scripts/build-dev-app.sh), flipped and read back before archiving.
      await fuseDesktopExecutable(platform, appDir, join(appDir, linuxExe));
      await assertDesktopFuses(platform, appDir, join(appDir, linuxExe), desktopFileName);
      await prepareCompileCache(linuxExe);
      const wrapperName = linuxDesktopWrapperName(options.channel);
      const wrapperPath = join(appDir, wrapperName);
      await writeFile(wrapperPath, buildLinuxDesktopWrapper(linuxExe), "utf8");
      await chmod(wrapperPath, 0o755);
      if (await pathExists(iconSrc)) await copyFile(iconSrc, join(appDir, "icon.png"));
      await writeFile(
        join(appDir, `${linuxExe}.desktop`),
        buildLinuxDesktopEntry({ appName, exeName: linuxExe, channel: options.channel }),
        "utf8",
      );
      await rt.requireCommand(runner, "tar", ["-czf", desktopPackagePath, "-C", join(workDir, "stage"), desktopStem], {
        env: { COPYFILE_DISABLE: "1" },
      });
    } else {
      const winExe = `${appName}.exe`;
      const electronExe = join(appDir, "electron.exe");
      await assertRegularFile(electronExe, "Electron Windows executable");
      await assertPlatformBinaryArch(electronExe, "windows", arch, "Electron Windows executable");
      await rename(electronExe, join(appDir, winExe));
      // Before the fuses (and any signing): Electron names its notification shortcut after ProductName (#7235).
      const exeIdentity = { displayName: appName, version, iconPath: join(repoRoot, "assets", "goat2", "goat2-windows.ico") };
      await stampWindowsExeIdentity(join(appDir, winExe), exeIdentity);
      // Integrity resource + the macOS fuse policy, read back before NSIS packs the folder (its payload is compressed,
      // so verify-release-artifacts checks the installed folder again).
      await fuseDesktopExecutable(platform, appDir, join(appDir, winExe));
      await assertDesktopFuses(platform, appDir, join(appDir, winExe), desktopFileName);
      const identityIssues = await windowsExeIdentityIssues(join(appDir, winExe), exeIdentity);
      if (identityIssues.length > 0) throw new Error(`${desktopFileName}: ${identityIssues.join("; ")}`);
      await prepareCompileCache(winExe);
      await writeFile(
        join(appDir, ...WINDOWS_UNINSTALL_CLOSE_SCRIPT.split("\\")),
        buildWindowsUninstallCloseScript(winExe),
        "utf8",
      );
      const uninstallInventory = await collectWindowsUninstallInventory(appDir);
      const nsiPath = join(keptStageRoot ?? workDir, "installer.nsi");
      await writeFile(
        nsiPath,
        buildWindowsNsisScript({
          appName,
          exeName: winExe,
          version,
          channel: options.channel,
          stageDir: appDir,
          outputExePath: desktopPackagePath,
          uninstallInventory,
        }),
        "utf8",
      );
      await rt.requireCommand(runner, "makensis", [nsiPath]);
    }

    return { platform, arch, shortSha, hostArchivePath, desktopPackagePath, compileCache };
  } finally {
    await rm(workDir, { recursive: true, force: true });
  }
}

function readRequiredArg(argv: readonly string[], index: number, flag: string): string {
  const value = argv[index];
  if (value === undefined || value.startsWith("--")) throw new Error(`${flag} requires a value.`);
  return value;
}

/** Resolves --windows-stage-dir: an empty or missing folder, so no leftover file is packed. */
async function prepareWindowsStageDir(dir: string | undefined): Promise<string | undefined> {
  if (dir === undefined) return undefined;
  const root = resolve(dir);
  if ((await pathExists(root)) && (await readdir(root)).length > 0) {
    throw new Error(`--windows-stage-dir must be empty or missing: ${root}`);
  }
  await mkdir(root, { recursive: true });
  return root;
}

export function parsePackagePlatformArgs(argv: readonly string[]): PackagePlatformReleaseOptions {
  let platform: CrossPlatform | "" = "";
  let arch: CrossArch | "" = "";
  let channel: ReleaseChannel | "" = "";
  let version = "";
  let sha = "";
  let binDir = "";
  let outputDir = "";
  let serverRuntimeDir = "";
  let cuaDriverDir: string | undefined;
  let hostOnly = false;
  let publicKeyFile: string | undefined;
  let repoRoot: string | undefined;
  let electronDist: string | undefined;
  let branch: string | undefined;
  let buildVersion: string | undefined;
  let windowsStageDir: string | undefined;
  let compileCache: "prepare" | "skip" = "prepare";

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--platform") platform = rt.validateCrossPlatform(readRequiredArg(argv, ++i, "--platform"));
    else if (arg === "--arch") arch = rt.validateCrossArch(readRequiredArg(argv, ++i, "--arch"));
    else if (arg === "--channel") {
      const val = readRequiredArg(argv, ++i, "--channel");
      if (val !== "nightly" && val !== "stable") throw new Error(`--channel must be nightly or stable, got: ${val}`);
      channel = val;
    } else if (arg === "--version") version = readRequiredArg(argv, ++i, "--version");
    else if (arg === "--sha") sha = readRequiredArg(argv, ++i, "--sha");
    else if (arg === "--bin-dir") binDir = readRequiredArg(argv, ++i, "--bin-dir");
    else if (arg === "--output-dir") outputDir = readRequiredArg(argv, ++i, "--output-dir");
    else if (arg === "--server-runtime-dir") serverRuntimeDir = readRequiredArg(argv, ++i, "--server-runtime-dir");
    else if (arg === "--cua-driver-dir") cuaDriverDir = readRequiredArg(argv, ++i, "--cua-driver-dir");
    else if (arg === "--host-only") hostOnly = true;
    else if (arg === "--public-key-file") publicKeyFile = readRequiredArg(argv, ++i, "--public-key-file");
    else if (arg === "--repo-root") repoRoot = readRequiredArg(argv, ++i, "--repo-root");
    else if (arg === "--electron-dist") electronDist = readRequiredArg(argv, ++i, "--electron-dist");
    else if (arg === "--branch") branch = readRequiredArg(argv, ++i, "--branch");
    else if (arg === "--build-version") buildVersion = readRequiredArg(argv, ++i, "--build-version");
    else if (arg === "--windows-stage-dir") windowsStageDir = readRequiredArg(argv, ++i, "--windows-stage-dir");
    else if (arg === "--compile-cache") {
      const val = readRequiredArg(argv, ++i, "--compile-cache");
      if (val !== "prepare" && val !== "skip") throw new Error(`--compile-cache must be prepare or skip, got: ${val}`);
      compileCache = val;
    } else throw new Error(`Unknown option: ${String(arg)}`);
  }

  if (!platform) throw new Error("Missing required flag: --platform");
  if (!arch) throw new Error("Missing required flag: --arch");
  if (!channel) throw new Error("Missing required flag: --channel");
  if (!version) throw new Error("Missing required flag: --version");
  if (!sha) throw new Error("Missing required flag: --sha");
  if (!binDir) throw new Error("Missing required flag: --bin-dir");
  if (!outputDir) throw new Error("Missing required flag: --output-dir");
  if (!serverRuntimeDir) throw new Error("Missing required flag: --server-runtime-dir");

  return {
    platform,
    arch,
    channel,
    version,
    sha,
    binDir,
    outputDir,
    serverRuntimeDir,
    ...(cuaDriverDir !== undefined ? { cuaDriverDir } : {}),
    ...(hostOnly ? { hostOnly } : {}),
    ...(publicKeyFile !== undefined ? { publicKeyFile } : {}),
    ...(repoRoot !== undefined ? { repoRoot } : {}),
    ...(electronDist !== undefined ? { electronDist } : {}),
    ...(branch !== undefined ? { branch } : {}),
    ...(buildVersion !== undefined ? { buildVersion } : {}),
    ...(windowsStageDir !== undefined ? { windowsStageDir } : {}),
    compileCache,
  };
}

if (rt.isMainModule(import.meta.url)) {
  try {
    const options = parsePackagePlatformArgs(process.argv.slice(2));
    const result = await packagePlatformRelease(options);
    process.stdout.write(
      `Packaged GOAT 2 ${result.platform}-${result.arch} release (${result.shortSha}):\n` +
        (result.desktopPackagePath !== null ? `  Desktop: ${result.desktopPackagePath}\n` : "") +
        `  Host:    ${result.hostArchivePath}\n`,
    );
  } catch (error) {
    process.stderr.write(
      `package-platform-release: ${error instanceof Error ? error.message : String(error)}\n`,
    );
    process.exit(1);
  }
}

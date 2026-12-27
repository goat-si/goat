// Platform (Linux/Windows) fixtures shared by the release verifier tests: a fake command runner standing in for
// tar, pwsh and the packaged binaries, and a seeded Windows install folder (the --staged-app-dir NSIS installs into).
import { windowsCliLaunchers } from "./windows-cli-launcher.ts";
import { generateKeyPairSync } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import {
  GOAT2_ASIDE_ACP_BINARY, GOAT2_CLI_BINARIES, GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_SERVER_HELPERS, serverAsideAcpRelPath, serverSandboxRelPaths, legacyNodeStandInRelPath, cliArchiveStem, desktopPackageFileName,
  type CommandResult, type CommandRunner, type CrossArch, type CrossPlatform,
} from "./release-types.ts";
import { buildMinimalElfBuffer, buildMinimalPeBuffer } from "./verify-binary-format.ts";
import { stageDesktopAppFixture } from "./desktop-fuses.ts";
import { seedServerPieces } from "./release-test-fixtures.ts";

export const SERVER_ONLY_KEY_PEM = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();

// The desktop app ships no Node runtime (no Node helper ships after forge Step 6B and Node Exit EH-2).
export async function seedDesktopHelpers(resourcesDir: string): Promise<void> {
  for (const h of GOAT2_SERVER_HELPERS) {
    await mkdir(join(resourcesDir, h, "dist"), { recursive: true });
    await mkdir(join(resourcesDir, h, "node_modules"), { recursive: true });
    await writeFile(join(resourcesDir, h, "package.json"), "{}");
    await writeFile(join(resourcesDir, h, "dist", "main.js"), "// helper\n");
  }
  await mkdir(join(resourcesDir, "bin", "speech-engine"), { recursive: true });
  for (const name of ["contract.json", "libtranscribe.so", "transcribe.dll"]) {
    await writeFile(join(resourcesDir, "bin", "speech-engine", name), "{}");
  }
}

export function createMockPlatformRunner(params: {
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly version: string;
  readonly channel: "nightly" | "stable";
  readonly sha: string;
  readonly shortSha: string;
  readonly binaryArchOverride?: CrossArch;
  readonly badDesktopEntries?: readonly string[];
  readonly desktopExecLine?: string;
  readonly pubKeyPem?: string;
  readonly winZipLines?: readonly string[];
  readonly omitServerPieces?: readonly string[];
  readonly serverKeyPem?: string;
  /** Exit code of the retired Node's stand-in for --version (default 0). */
  readonly nodeStandInExitCode?: number;
  /** Bytes at the stand-in's path (default: this archive's goat2-screen-cell). */
  readonly nodeStandInBytes?: Buffer;
  readonly penVersionStdout?: string;
  /** What goat2-pen-rust version prints (default: this release's `pen <version>`). */
  readonly penRustVersionStdout?: string;
}): CommandRunner {
  const stem = cliArchiveStem(params.platform, params.arch);
  const desktopStem = desktopPackageFileName(params.channel, params.version, params.shortSha, params.platform, params.arch).replace(/\.tar\.gz$/u, "");
  const linuxExe = params.channel === "nightly" ? "goat2-desktop-nightly" : "goat2-desktop";
  const binArch = params.binaryArchOverride ?? params.arch;
  const expectedBins = params.platform === "windows" ? GOAT2_CLI_BINARIES.map((b) => `${b}.exe`) : [...GOAT2_CLI_BINARIES];
  const manifestBins = [...expectedBins, ...serverSandboxRelPaths(params.platform), serverAsideAcpRelPath(params.platform), ...GOAT2_PEN_BINARIES.map((b) => (params.platform === "windows" ? `${b}.exe` : b))];

  return async (program, args, options): Promise<CommandResult> => {
    if ((program.endsWith("/node/bin/node") || program.endsWith("node.exe")) && args[0] === "--version") {
      return { exitCode: params.nodeStandInExitCode ?? 0, stdout: "goat2-screen-cell 1.0.0\n", stderr: "" };
    }
    if ((program.endsWith("/goat2-pen") || program.endsWith("goat2-pen.exe")) && args[0] === "version") return { exitCode: 0, stdout: params.penVersionStdout ?? `pen ${params.version}\n`, stderr: "" };
    if ((program.endsWith("/goat2-pen-rust") || program.endsWith("goat2-pen-rust.exe")) && args[0] === "version") return { exitCode: 0, stdout: params.penRustVersionStdout ?? `pen ${params.version}\n`, stderr: "" };
    if (program === "tar" && args[0] === "-tzf") {
      const target = args[1] ?? "";
      if (target.includes("GOAT-2-")) {
        const wrapperName = params.channel === "nightly" ? "goat2-desktop-nightly.sh" : "goat2-desktop.sh";
        const entries = params.badDesktopEntries ?? [
          `${desktopStem}/`,
          `${desktopStem}/${linuxExe}`,
          `${desktopStem}/${wrapperName}`,
          `${desktopStem}/${linuxExe}.desktop`,
          `${desktopStem}/resources/app.asar`,
          ...GOAT2_CLI_BINARIES.map((b) => `${desktopStem}/resources/bin/${b}`),
        ];
        return { exitCode: 0, stdout: `${entries.join("\n")}\n`, stderr: "" };
      }
      return {
        exitCode: 0,
        stdout: `${[`${stem}/`, ...expectedBins.map((b) => `${stem}/${b}`), `${stem}/LICENSE`, `${stem}/NOTICE`, `${stem}/runtime-manifest.json`].join("\n")}\n`,
        stderr: "",
      };
    }
    if (program === "tar" && args[0] === "-tvzf") {
      return {
        exitCode: 0,
        stdout: `${[`drwxr-xr-x 0/0 0 Dec 3 00:00 ${stem}/`, ...expectedBins.map((b) => `-rwxr-xr-x 0/0 100 Dec 3 00:00 ${stem}/${b}`), `-rw-r--r-- 0/0 10 Dec 3 00:00 ${stem}/LICENSE`, `-rw-r--r-- 0/0 10 Dec 3 00:00 ${stem}/NOTICE`, `-rw-r--r-- 0/0 99 Dec 3 00:00 ${stem}/runtime-manifest.json`].join("\n")}\n`,
        stderr: "",
      };
    }
    if (program === "tar" && args[0] === "-xzf") {
      const archive = args[1] ?? "";
      const dest = args[args.indexOf("-C") + 1] ?? "";
      const elfBytes = buildMinimalElfBuffer(binArch);
      if (archive.includes("GOAT-2-")) {
        const wrapperName = params.channel === "nightly" ? "goat2-desktop-nightly.sh" : "goat2-desktop.sh";
        const appRoot = join(dest, desktopStem);
        await mkdir(join(appRoot, "resources", "bin"), { recursive: true });
        await stageDesktopAppFixture(appRoot, "linux", linuxExe, elfBytes);
        await writeFile(join(appRoot, wrapperName), `#!/usr/bin/env sh\nexec "./${linuxExe}" "$@"\n`);
        await writeFile(
          join(appRoot, `${linuxExe}.desktop`),
          `[Desktop Entry]\nType=Application\n${params.desktopExecLine ?? `Exec=${wrapperName} %U`}\n`,
        );
        for (const b of [...GOAT2_CLI_BINARIES, ...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY, "hc", "libonnxruntime.so"]) {
          await writeFile(join(appRoot, "resources", "bin", b), elfBytes, { mode: 0o755 });
        }
        await mkdir(join(appRoot, "resources", "herdr-core"), { recursive: true });
        await writeFile(join(appRoot, "resources", "herdr-core", "LICENSE"), "Apache-2.0\n");
        await writeFile(join(appRoot, "resources", "THIRD-PARTY-NOTICES.txt"), "notices\n");
        await writeFile(join(appRoot, "resources", "herdr-core", "THIRD-PARTY-NOTICES"), "notices\n");
        await seedDesktopHelpers(join(appRoot, "resources"));
        if (params.pubKeyPem !== undefined) {
          await writeFile(join(appRoot, "resources", "release-public-key.pem"), params.pubKeyPem, "utf8");
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      }
      const rootDir = join(dest, stem);
      await mkdir(rootDir, { recursive: true });
      for (const b of expectedBins) await writeFile(join(rootDir, b), elfBytes);
      const serverExeBytes = elfBytes;
      await writeFile(join(rootDir, "LICENSE"), "MIT\n");
      await writeFile(join(rootDir, "NOTICE"), "Notice\n");
      await writeFile(
        join(rootDir, "runtime-manifest.json"),
        JSON.stringify({ schemaVersion: 1, version: params.version, channel: params.channel, commit: params.sha, platform: params.platform, arch: params.arch, binaries: manifestBins }),
      );
      await seedServerPieces(rootDir, params.platform, params.arch, serverExeBytes, params.serverKeyPem ?? params.pubKeyPem ?? SERVER_ONLY_KEY_PEM, params.omitServerPieces);
      if (params.nodeStandInBytes !== undefined) await writeFile(join(rootDir, legacyNodeStandInRelPath(params.platform)), params.nodeStandInBytes, { mode: 0o755 });
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "pwsh" && args.some((a) => a.includes("ZipFile"))) {
      const lines = params.winZipLines ?? [
        `D\t${stem}/`,
        ...expectedBins.map((b) => `F\t${stem}/${b}`),
        `F\t${stem}/LICENSE`,
        `F\t${stem}/NOTICE`,
        `F\t${stem}/runtime-manifest.json`,
      ];
      return { exitCode: 0, stdout: `${lines.join("\n")}\n`, stderr: "" };
    }
    if (program === "pwsh" && args.some((a) => a.includes("Expand-Archive"))) {
      const dest = options?.env?.["GOAT2_ZIP_DEST"] ?? "";
      const rootDir = join(dest, stem);
      await mkdir(rootDir, { recursive: true });
      const peBytes = buildMinimalPeBuffer(binArch);
      for (const b of expectedBins) await writeFile(join(rootDir, b), peBytes);
      const serverExeBytes = peBytes;
      await writeFile(join(rootDir, "LICENSE"), "MIT\n");
      await writeFile(join(rootDir, "NOTICE"), "Notice\n");
      await writeFile(
        join(rootDir, "runtime-manifest.json"),
        JSON.stringify({ schemaVersion: 1, version: params.version, channel: params.channel, commit: params.sha, platform: params.platform, arch: params.arch, binaries: manifestBins }),
      );
      await seedServerPieces(rootDir, params.platform, params.arch, serverExeBytes, params.serverKeyPem ?? params.pubKeyPem ?? SERVER_ONLY_KEY_PEM, params.omitServerPieces);
      if (params.nodeStandInBytes !== undefined) await writeFile(join(rootDir, legacyNodeStandInRelPath(params.platform)), params.nodeStandInBytes, { mode: 0o755 });
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    return { exitCode: 0, stdout: "ok", stderr: "" };
  };
}

export async function seedWindowsStagedApp(
  stagedDir: string,
  channel: "nightly" | "stable",
  arch: CrossArch,
  pubKeyPem?: string,
): Promise<void> {
  const appName = channel === "nightly" ? "GOAT 2 (Nightly)" : "GOAT 2";
  await mkdir(join(stagedDir, "resources", "bin"), { recursive: true });
  const peBytes = buildMinimalPeBuffer(arch);
  await stageDesktopAppFixture(stagedDir, "windows", `${appName}.exe`, peBytes);
  for (const bin of [...GOAT2_CLI_BINARIES, ...GOAT2_PEN_BINARIES, GOAT2_ASIDE_ACP_BINARY]) {
    await writeFile(join(stagedDir, "resources", "bin", `${bin}.exe`), peBytes);
  }
  for (const cuaBin of ["cua-driver.exe", "cua-cursor-theme.exe", "cua-driver-uia.exe"]) {
    await writeFile(join(stagedDir, "resources", "bin", cuaBin), peBytes);
  }
  await writeFile(join(stagedDir, "resources", "bin", "onnxruntime.dll"), peBytes);
  await writeFile(join(stagedDir, "resources", "bin", "hc.exe"), buildMinimalPeBuffer("x64"));
  await mkdir(join(stagedDir, "resources", "bin", "conpty", "x64"), { recursive: true });
  await writeFile(join(stagedDir, "resources", "bin", "conpty", "conpty.dll"), buildMinimalPeBuffer("x64"));
  await writeFile(join(stagedDir, "resources", "bin", "conpty", "x64", "OpenConsole.exe"), buildMinimalPeBuffer("x64"));
  await mkdir(join(stagedDir, "resources", "herdr-core", "THIRD-PARTY-NOTICES"), { recursive: true });
  await writeFile(join(stagedDir, "resources", "herdr-core", "LICENSE"), "Apache-2.0\n");
  await writeFile(join(stagedDir, "resources", "THIRD-PARTY-NOTICES.txt"), "notices\n");
  await mkdir(join(stagedDir, "resources", "cli"), { recursive: true });
  for (const launcher of windowsCliLaunchers()) await writeFile(join(stagedDir, ...launcher.rel.split("\\")), launcher.text);
  await seedDesktopHelpers(join(stagedDir, "resources"));
  if (pubKeyPem !== undefined) {
    await writeFile(join(stagedDir, "resources", "release-public-key.pem"), pubKeyPem, "utf8");
  }
}

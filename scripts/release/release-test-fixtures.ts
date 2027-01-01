// Shared fixtures for the scripts/release tests: a cross-platform packaging repo (package-mac-release.test.ts,
// cua-artifacts.test.ts) and the extracted server archive pieces (verify-release-artifacts.test.ts).
import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { copyFile, mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import {
  GOAT2_ASIDE_ACP_BINARY, GOAT2_CLI_BINARIES, GOAT2_PEN_BINARIES, GOAT2_SERVER_HELPERS, legacyUpdateCompatEntries, releaseServerArchiveEntries, serverAsideAcpRelPath, serverSandboxRelPaths,
  type CrossArch, type ReleasePlatform,
} from "./release-types.ts";
import { buildMinimalElfBuffer, buildMinimalPeBuffer } from "./verify-binary-format.ts";
import { withElectronFuseWire } from "./desktop-fuses.ts";

export const gzipHelp = { exitCode: 0, stdout: "--rsyncable", stderr: "" };

export function releaseTarInputs(args: readonly string[]) {
  assert.equal(args[0], "-cf");
  assert.equal(args[2], "--use-compress-program=gzip -n --rsyncable");
  assert.equal(args.at(-3), "-C");
  const [archive, parent, stem] = [args[1], args.at(-2), args.at(-1)];
  assert.ok(archive && parent && stem);
  return { archive, parent, stem };
}

/** The GOAT2_BUILD_VERSION stamped into the fake goat2-host (packages pass it as buildVersion). */
export const TEST_BUILD_VERSION = "goat2-v0.0.0-fixture";

export async function seedCrossPlatformRepo(
  baseDir: string,
  platform: "linux" | "windows",
  arch: "x64" | "arm64",
): Promise<{
  readonly repoRoot: string;
  readonly binDir: string;
  readonly electronDist: string;
  readonly pubKeyFile: string;
  readonly serverRuntimeDir: string;
}> {
  const repoRoot = join(baseDir, "repo");
  const binDir = join(baseDir, "target-release");
  const electronDist = join(baseDir, "electron-dist");
  await mkdir(join(repoRoot, "apps", "desktop", "dist"), { recursive: true });
  await mkdir(join(repoRoot, "apps", "desktop", "scripts"), { recursive: true });
  await mkdir(join(repoRoot, "apps", "web", "dist"), { recursive: true });
  for (const helper of GOAT2_SERVER_HELPERS) {
    await mkdir(join(repoRoot, "build", `${helper}-deploy`, "dist"), { recursive: true });
    await mkdir(join(repoRoot, "build", `${helper}-deploy`, "node_modules"), { recursive: true });
    await writeFile(join(repoRoot, "build", `${helper}-deploy`, "package.json"), "{}");
    await writeFile(join(repoRoot, "build", `${helper}-deploy`, "dist", "main.js"), "// helper\n");
  }
  // The native speech engine scripts/stage-speech-engine.sh stages (every library name, so any platform finds its own).
  await mkdir(join(repoRoot, "build", "speech-engine-deploy", "licenses"), { recursive: true });
  await writeFile(join(repoRoot, "build", "speech-engine-deploy", "contract.json"), "{}");
  await writeFile(join(repoRoot, "build", "speech-engine-deploy", "licenses", "LICENSE"), "MIT\n");
  for (const lib of ["libtranscribe.so", "transcribe.dll"]) {
    await writeFile(join(repoRoot, "build", "speech-engine-deploy", lib), "lib\n");
  }
  await mkdir(binDir, { recursive: true });
  await mkdir(join(electronDist, "resources"), { recursive: true });

  await writeFile(join(repoRoot, "LICENSE"), "MIT\n");
  await writeFile(join(repoRoot, "NOTICE"), "Notice\n");
  await writeFile(join(repoRoot, "build", "THIRD-PARTY-NOTICES.txt"), "notices\n");
  await mkdir(join(repoRoot, "apps", "chrome-extension", "dist-cws"), { recursive: true });
  await writeFile(join(repoRoot, "apps", "chrome-extension", "dist-cws", "goat-browser-bridge.zip"), "extension\n");
  await writeFile(join(repoRoot, "apps", "desktop", "dist", "main.js"), "console.log('ok');\n");
  await writeFile(join(repoRoot, "apps", "desktop", "scripts", "pack-app-asar.ts"), "// stub\n");
  await writeFile(join(repoRoot, "apps", "web", "dist", "index.html"), "<html></html>\n");
  for (const dir of ["assets/goat2", "assets/goat2/nightly"]) {
    await mkdir(join(repoRoot, dir), { recursive: true });
    for (const icon of ["goat2-512.png", "goat2-windows.ico"]) {
      await copyFile(new URL(`../../${dir}/${icon}`, import.meta.url), join(repoRoot, dir, icon));
    }
  }
  await mkdir(join(repoRoot, "crates", "goat2-host"), { recursive: true });
  await writeFile(join(repoRoot, "crates", "goat2-host", "Cargo.toml"), '[package]\nname = "goat2-host"\nversion = "0.0.0"\n');
  await writeFile(join(electronDist, "resources", "default_app.asar"), "default");
  const binBytes = platform === "windows" ? buildMinimalPeBuffer(arch) : buildMinimalElfBuffer(arch);
  await writeFile(join(electronDist, platform === "windows" ? "electron.exe" : "electron"), withElectronFuseWire(binBytes, platform));
  for (const bin of [...GOAT2_CLI_BINARIES, ...GOAT2_PEN_BINARIES]) {
    const name = platform === "windows" ? `${bin}.exe` : bin;
    // goat2-host carries its version stamp the way option_env!("GOAT2_BUILD_VERSION") embeds it.
    const bytes = bin === "goat2-host" ? Buffer.concat([binBytes, Buffer.from(TEST_BUILD_VERSION)]) : binBytes;
    await writeFile(join(binDir, name), bytes, { mode: 0o755 });
  }
  for (const rel of serverSandboxRelPaths(platform)) await writeFile(join(binDir, rel), binBytes, { mode: 0o755 });
  await writeFile(join(binDir, serverAsideAcpRelPath(platform)), binBytes, { mode: 0o755 });
  // What scripts/release/fetch-server-runtime.ts lays out: hc and ONNX Runtime.
  const serverRuntimeDir = join(baseDir, "server-runtime");
  await mkdir(serverRuntimeDir, { recursive: true });
  if (platform === "linux") {
    await writeFile(join(serverRuntimeDir, "hc"), binBytes, { mode: 0o755 });
    await writeFile(join(serverRuntimeDir, "libonnxruntime.so"), binBytes, { mode: 0o755 });
    await mkdir(join(serverRuntimeDir, "herdr-core"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "herdr-core", "LICENSE"), "Apache-2.0\n");
    await writeFile(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES"), "notices\n");
    await writeFile(join(serverRuntimeDir, "cua-driver"), binBytes, { mode: 0o755 });
    await writeFile(join(serverRuntimeDir, "cua-cursor-theme"), binBytes, { mode: 0o755 });
    await mkdir(join(serverRuntimeDir, "wayland-helper", "winrects@cua"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "wayland-helper", "install.sh"), "#!/usr/bin/env sh\n", { mode: 0o755 });
    await writeFile(join(serverRuntimeDir, "wayland-helper", "winrects@cua", "metadata.json"), '{"uuid":"winrects@cua"}\n');
    await writeFile(join(serverRuntimeDir, "wayland-helper", "winrects@cua", "extension.js"), "// ext\n");
  } else {
    await writeFile(join(serverRuntimeDir, "hc.exe"), buildMinimalPeBuffer("x64"));
    await writeFile(join(serverRuntimeDir, "onnxruntime.dll"), binBytes);
    await mkdir(join(serverRuntimeDir, "conpty", "x64"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "conpty", "conpty.dll"), buildMinimalPeBuffer("x64"));
    await writeFile(join(serverRuntimeDir, "conpty", "x64", "OpenConsole.exe"), buildMinimalPeBuffer("x64"));
    await mkdir(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "herdr-core", "LICENSE"), "Apache-2.0\n");
    await writeFile(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES", "herdr-core.txt"), "notices\n");
    await writeFile(join(serverRuntimeDir, "cua-driver.exe"), binBytes);
    await writeFile(join(serverRuntimeDir, "cua-cursor-theme.exe"), binBytes);
    await writeFile(join(serverRuntimeDir, "cua-driver-uia.exe"), binBytes);
  }
  const { publicKey } = generateKeyPairSync("ed25519");
  const pubKeyFile = join(baseDir, "release-public-key.pem");
  await writeFile(pubKeyFile, publicKey.export({ type: "spki", format: "pem" }).toString());
  return { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir };
}

// Seeds the server pieces (hc, Pen 2 nodes, stand-ins) an extracted server archive must hold, except `omit`.
export async function seedServerPieces(
  rootDir: string,
  platform: ReleasePlatform,
  arch: CrossArch,
  exeBytes: Buffer,
  keyPem: string,
  omit: readonly string[] = [],
): Promise<void> {
  const seeded = new Set(["LICENSE", "NOTICE", "runtime-manifest.json", ...GOAT2_CLI_BINARIES.flatMap((b) => [b, `${b}.exe`])]);
  for (const rel of [...releaseServerArchiveEntries(platform, arch), ...legacyUpdateCompatEntries(platform, arch)]) {
    if (seeded.has(rel) || omit.includes(rel)) continue;
    if (rel.endsWith("/")) {
      await mkdir(join(rootDir, rel), { recursive: true });
    } else {
      await mkdir(join(rootDir, rel, ".."), { recursive: true });
      const isWinX64Hc = platform === "windows" && (rel === "hc.exe" || rel === "conpty/conpty.dll" || rel === "conpty/x64/OpenConsole.exe");
      const isBin =
        rel === "hc" ||
        rel === "node/bin/node" ||
        rel === "node/node.exe" ||
        rel === "libonnxruntime.so" ||
        rel === "onnxruntime.dll" ||
        rel === "goat2-pen" ||
        rel === "goat2-pen.exe" ||
        rel === "goat2-pen-rust" ||
        rel === "goat2-pen-rust.exe" ||
        rel === "goat2-sandbox-exec" ||
        rel === GOAT2_ASIDE_ACP_BINARY ||
        rel === `${GOAT2_ASIDE_ACP_BINARY}.exe` ||
        rel === "cua-driver" ||
        rel === "cua-cursor-theme" ||
        rel === "cua-driver.exe" ||
        rel === "cua-cursor-theme.exe" ||
        rel === "cua-driver-uia.exe";
      const content = isWinX64Hc ? buildMinimalPeBuffer("x64") : isBin ? exeBytes : rel === "release-public-key.pem" ? keyPem : "piece\n";
      await writeFile(join(rootDir, rel), content, { mode: 0o755 });
    }
  }
}

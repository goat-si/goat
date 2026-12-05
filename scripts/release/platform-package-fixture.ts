import { generateKeyPairSync } from "node:crypto";
import { copyFile, mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { GOAT2_CLI_BINARIES, GOAT2_PEN_BINARY, GOAT2_SERVER_HELPERS } from "./release-types.ts";
import { buildMinimalElfBuffer, buildMinimalPeBuffer } from "./verify-binary-format.ts";
import { withElectronFuseWire } from "./desktop-fuses.ts";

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
  await mkdir(join(repoRoot, "assets", "goat2"), { recursive: true });
  for (const helper of GOAT2_SERVER_HELPERS) {
    await mkdir(join(repoRoot, "build", `${helper}-deploy`, "dist"), { recursive: true });
    await mkdir(join(repoRoot, "build", `${helper}-deploy`, "node_modules"), { recursive: true });
    await writeFile(join(repoRoot, "build", `${helper}-deploy`, "package.json"), "{}");
    await writeFile(join(repoRoot, "build", `${helper}-deploy`, "dist", "main.js"), "// helper\n");
  }
  await mkdir(binDir, { recursive: true });
  await mkdir(join(electronDist, "resources"), { recursive: true });

  await writeFile(join(repoRoot, "LICENSE"), "MIT\n");
  await writeFile(join(repoRoot, "NOTICE"), "Notice\n");
  await writeFile(join(repoRoot, "apps", "desktop", "dist", "main.js"), "console.log('ok');\n");
  await writeFile(join(repoRoot, "apps", "desktop", "scripts", "pack-app-asar.ts"), "// stub\n");
  await writeFile(join(repoRoot, "apps", "web", "dist", "index.html"), "<html></html>\n");
  await writeFile(join(repoRoot, "assets", "goat2", "goat2-512.png"), "png");
  await writeFile(join(electronDist, "resources", "default_app.asar"), "default");
  if (platform === "linux") {
    await writeFile(join(electronDist, "chrome-sandbox"), buildMinimalElfBuffer(arch), { mode: 0o755 });
    await mkdir(join(repoRoot, "scripts/release"), { recursive: true });
    await copyFile(new URL("./linux-install-update", import.meta.url), join(repoRoot, "scripts/release/linux-install-update"));
  }
  const binBytes = platform === "windows" ? buildMinimalPeBuffer(arch) : buildMinimalElfBuffer(arch);
  await writeFile(join(electronDist, platform === "windows" ? "electron.exe" : "electron"), withElectronFuseWire(binBytes, platform));
  for (const bin of [...GOAT2_CLI_BINARIES, GOAT2_PEN_BINARY]) {
    const name = platform === "windows" ? `${bin}.exe` : bin;
    await writeFile(join(binDir, name), binBytes, { mode: 0o755 });
  }
  await writeFile(join(binDir, platform === "windows" ? `${GOAT2_PEN_BINARY}.exe` : GOAT2_PEN_BINARY), binBytes, { mode: 0o755 });
  // What scripts/release/fetch-server-runtime.ts lays out: the pinned Node, and hc where the target ships it.
  const serverRuntimeDir = join(baseDir, "server-runtime");
  const nodeRel = platform === "windows" ? join("node", "node.exe") : join("node", "bin", "node");
  await mkdir(join(serverRuntimeDir, nodeRel, ".."), { recursive: true });
  await writeFile(join(serverRuntimeDir, nodeRel), binBytes, { mode: 0o755 });
  await writeFile(join(serverRuntimeDir, "node", "LICENSE"), "Node license\n");
  if (platform === "linux") {
    await writeFile(join(serverRuntimeDir, "hc"), binBytes, { mode: 0o755 });
    await writeFile(join(serverRuntimeDir, "libonnxruntime.so"), binBytes, { mode: 0o755 });
    await mkdir(join(serverRuntimeDir, "herdr-core"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "herdr-core", "LICENSE"), "Apache-2.0\n");
    await writeFile(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES"), "notices\n");
  } else {
    await writeFile(join(serverRuntimeDir, "hc.exe"), buildMinimalPeBuffer("x64"));
    await writeFile(join(serverRuntimeDir, "onnxruntime.dll"), binBytes);
    await mkdir(join(serverRuntimeDir, "conpty", "x64"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "conpty", "conpty.dll"), buildMinimalPeBuffer("x64"));
    await writeFile(join(serverRuntimeDir, "conpty", "x64", "OpenConsole.exe"), buildMinimalPeBuffer("x64"));
    await mkdir(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "herdr-core", "LICENSE"), "Apache-2.0\n");
    await writeFile(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES", "herdr-core.txt"), "notices\n");
  }
  const { publicKey } = generateKeyPairSync("ed25519");
  const pubKeyFile = join(baseDir, "release-public-key.pem");
  await writeFile(pubKeyFile, publicKey.export({ type: "spki", format: "pem" }).toString());
  return { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir };
}

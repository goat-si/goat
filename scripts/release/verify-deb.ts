import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { linuxDebPackageName, linuxDebVersion, type CommandRunner, type CrossArch, type ReleaseChannel } from "./release-types.ts";
import { inspectLinuxDesktopTree } from "./verify-binary-format.ts";
import { removeTempTree } from "./temp-cleanup.ts";

export async function verifyDebArtifact(params: {
  readonly dir: string;
  readonly debName: string;
  readonly channel: ReleaseChannel;
  readonly version: string;
  readonly arch: CrossArch;
  readonly runner: CommandRunner;
  readonly problems: string[];
  readonly checks: string[];
  readonly bundledPublicKeySha256: string | null;
}): Promise<void> {
  const { dir, debName, channel, version, arch, runner, problems, checks, bundledPublicKeySha256 } = params;
  const debPath = join(dir, debName);
  const packageName = linuxDebPackageName(channel);
  const audit = await runner("python3", [fileURLToPath(new URL("./verify-deb.py", import.meta.url)), debPath, packageName, linuxDebVersion(version), arch === "x64" ? "amd64" : "arm64"]);
  if (audit.exitCode !== 0) {
    problems.push(`${debName}: Debian archive audit failed: ${(audit.stderr || audit.stdout).trim()}`);
    return;
  }
  checks.push(`${debName}: Debian control, paths, ownership and modes`);
  const tempDeb = await mkdtemp(join(tmpdir(), "goat2-verify-deb-"));
  try {
    const extracted = await runner("dpkg-deb", ["--extract", debPath, tempDeb]);
    if (extracted.exitCode !== 0) {
      problems.push(`${debName}: extraction failed: ${(extracted.stderr || extracted.stdout).trim()}`);
      return;
    }
    const appRoot = join(tempDeb, "opt", packageName);
    const tree = await inspectLinuxDesktopTree({ extractRoot: tempDeb, appRoot, label: debName, channel, arch, problems, checks });
    if (tree.bundledPublicKeySha256 !== bundledPublicKeySha256) problems.push(`${debName}: bundled public key differs from portable tar`);
    else checks.push(`${debName}: bundled public key matches portable tar`);
    const { checkDesktopFuses } = await import("./desktop-fuses.ts");
    await checkDesktopFuses({ platform: "linux", appDir: appRoot, exeName: packageName, label: debName, problems, checks });
  } finally {
    await removeTempTree(tempDeb);
  }
}

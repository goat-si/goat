// Files that are made once in the checkout and that packages and the release page carry as they are.
import { copyFile, lstat } from "node:fs/promises";
import { join } from "node:path";
import { hashFile, THIRD_PARTY_NOTICES_FILE, type AssetDigest } from "./release-types.ts";

/** The browser extension. goat2-host looks for it under this name (crates/goat2-host-screen/src/chrome_bridge/extension_package.rs). */
export const BROWSER_BRIDGE_PACKAGE = "goat-browser-bridge.zip";

export async function assertRegularFile(filePath: string, label: string): Promise<void> {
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

/** scripts/release/third-party-notices.ts writes the file before packaging. */
export async function copyThirdPartyNotices(repoRoot: string, destDir: string): Promise<void> {
  const source = join(repoRoot, "build", THIRD_PARTY_NOTICES_FILE);
  await assertRegularFile(source, THIRD_PARTY_NOTICES_FILE + " (run node scripts/release/third-party-notices.ts)");
  await copyFile(source, join(destDir, THIRD_PARTY_NOTICES_FILE));
}

/** What every desktop bundle carries in its resources folder. */
export async function copySharedResources(repoRoot: string, destDir: string): Promise<void> {
  await copyThirdPartyNotices(repoRoot, destDir);
  const source = join(repoRoot, "apps", "chrome-extension", "dist-cws", BROWSER_BRIDGE_PACKAGE);
  await assertRegularFile(source, BROWSER_BRIDGE_PACKAGE + " (run pnpm --filter @goat2/chrome-extension package:cws)");
  await copyFile(source, join(destDir, BROWSER_BRIDGE_PACKAGE));
}

/**
 * The files of the release page that no platform report covers, for the release manifest. Every full release has the
 * browser extension. Older release runs have no channel-safe web dist, and Stable then builds the web itself.
 */
export async function digestSharedAssets(dir: string, shortSha: string, partial: boolean): Promise<AssetDigest[]> {
  const digests: AssetDigest[] = [];
  for (const [name, required] of [[BROWSER_BRIDGE_PACKAGE, !partial], [`goat2-web-dist-${shortSha}.tar.gz`, false]] as const) {
    const filePath = join(dir, name);
    const info = await lstat(filePath).catch((error: NodeJS.ErrnoException) => {
      if (error.code !== "ENOENT") throw error;
      return null;
    });
    if (info === null) {
      if (required) throw new Error(`Missing required release asset: ${name}`);
      continue;
    }
    if (!info.isFile() || info.size === 0) throw new Error(`Release asset is not a non-empty regular file: ${name}`);
    const { size, sha256, sha512 } = await hashFile(filePath);
    digests.push({ name, size, sha256, sha512 });
  }
  return digests;
}

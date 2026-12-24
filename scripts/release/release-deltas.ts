/**
 * The delta half of `verify-release-artifacts.ts assemble`: patches from earlier releases of the same channel to this one
 * (`<asset>.from-<tag>.g2dt`) and one signed `delta-manifest-<os>-<arch>.json` per platform, for goat2-host
 * (crates/goat2-host-service/src/update/delta_apply.rs) and Desktop (apps/desktop/src/updates/deltaOta.ts). The earlier
 * archives come verified from fetch-prior-releases.ts. SHA256SUMS lists every file written here.
 */
import { mkdtemp, readdir, readFile, rm, writeFile, statfs } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  checkDeltaManifestTarget, deltaManifestFileName, deltaManifestPayload, parseDeltaManifest, serializeDeltaManifest, verifyDeltaManifest,
  DELTA_MANIFEST_MLDSA65_CONTEXT, type DeltaDescriptor, type UnsignedDeltaManifest,
} from "../../apps/desktop/src/updates/deltaManifest.ts";
import { applyG2dtPatch } from "../../apps/desktop/src/updates/g2dt.ts";
import { createG2dtPatch, DeltaTooLargeError } from "./binary-delta.ts";
import { desktopFeedExpiresAt, desktopFeedSerial } from "./desktop-feed.ts";
import { signMlDsa65Base64, type Mldsa65Signing } from "./mldsa65.ts";
import { compareSemverVersions } from "./publish-release.ts";
import {
  cliArchiveFileName, desktopPackageFileName, hashFile, hostFeedPlatformKey, parseReleaseTag, signEd25519Base64, validateSafeAssetFileName,
  type CrossArch, type ReleaseChannel, type ReleasePlatform,
} from "./release-types.ts";

/** A patch larger than this share of the full file is not worth a second download path. */
export const MAX_DELTA_PERCENT = 70;

const TARGETS: ReadonlyArray<readonly [ReleasePlatform, CrossArch]> = [
  ["darwin", "arm64"], ["linux", "x64"], ["linux", "arm64"], ["windows", "x64"], ["windows", "arm64"],
];

export interface DeltaTarget {
  /** `<os>-<arch>`, as in the manifest's name. */
  readonly platform: string;
  /** The updatable files: the server archive and the Desktop installer. */
  readonly files: readonly string[];
}

export interface ReleaseIdentity {
  readonly channel: ReleaseChannel;
  readonly version: string;
  readonly shortSha: string;
}

export function deltaTargets(release: ReleaseIdentity): DeltaTarget[] {
  return TARGETS.map(([platform, arch]) => ({
    platform: hostFeedPlatformKey(platform, arch),
    files: [cliArchiveFileName(platform, arch), desktopPackageFileName(release.channel, release.version, release.shortSha, platform, arch)],
  }));
}

/** The file of an earlier release that `file` replaces: Desktop installers carry their version and commit in the name. */
export function priorAssetName(file: string, release: ReleaseIdentity, priorVersion: string, priorNames: readonly string[]): string | undefined {
  const own = `GOAT-2-${release.channel}-${release.version}-${release.shortSha}`;
  if (!file.startsWith(own)) return priorNames.find((name) => name === file);
  const prefix = `GOAT-2-${release.channel}-${priorVersion}-`;
  const suffix = file.slice(own.length);
  return priorNames.find((name) => name.startsWith(prefix) && name.endsWith(suffix) && /^[0-9a-f]{12}$/u.test(name.slice(prefix.length, name.length - suffix.length)));
}

/** The earlier releases under `baseDir` (one folder per tag), newest first. */
async function priorReleases(baseDir: string, release: ReleaseIdentity): Promise<Array<{ readonly tag: string; readonly version: string; readonly names: readonly string[] }>> {
  const priors = [];
  for (const entry of await readdir(baseDir, { withFileTypes: true })) {
    if (!entry.isDirectory()) throw new Error(`Unexpected file in the delta base folder: ${entry.name}`);
    const { tag, version, channel, dryRun } = parseReleaseTag(entry.name);
    if (dryRun || channel !== release.channel || compareSemverVersions(version, release.version) >= 0) {
      throw new Error(`${tag} is not an earlier ${release.channel} release than ${release.version}.`);
    }
    priors.push({ tag, version, names: await readdir(join(baseDir, tag)) });
  }
  return priors.sort((a, b) => compareSemverVersions(b.version, a.version));
}

export interface WriteReleaseDeltasInput extends ReleaseIdentity {
  /** The release folder: holds the new files, receives patches and manifests. */
  readonly dir: string;
  readonly baseDir: string;
  /** The tag the installed goat2-host reports, and the URL its files are published under. */
  readonly releaseTag: string;
  readonly downloadBase: string;
  readonly builtAt: string;
  readonly ed25519PrivateKeyPem: string;
  /** Every key a client may check the manifest with. */
  readonly ed25519PublicKeysPem: readonly string[];
  readonly mldsa65: Mldsa65Signing | undefined;
  readonly log?: (line: string) => void;
  readonly freeBytes?: (dir: string) => Promise<number>;
}

/** Left on the disk after a patch and the file rebuilt from it. */
const PATCH_RESERVE_BYTES = 1024 ** 3;

export async function freeDiskBytes(dir: string): Promise<number> {
  const disk = await statfs(dir);
  return disk.bavail * disk.bsize;
}

/** Writes every useful patch and the signed manifests; answers the file names written. */
export async function writeReleaseDeltas(input: WriteReleaseDeltasInput): Promise<string[]> {
  const log = input.log ?? ((line: string) => process.stdout.write(`${line}\n`));
  const priors = await priorReleases(input.baseDir, input);
  const present = new Set(await readdir(input.dir));
  const written: string[] = [];
  const scratch = await mkdtemp(join(tmpdir(), "goat2-release-delta-"));
  try {
    for (const { platform, files } of deltaTargets(input)) {
      const deltas: DeltaDescriptor[] = [];
      for (const file of files.filter((name) => present.has(name))) {
        const target = await readFile(join(input.dir, file));
        const digest = await hashFile(join(input.dir, file));
        for (const prior of priors) {
          const priorName = priorAssetName(file, input, prior.version, prior.names);
          if (priorName === undefined) continue;
          const basePath = join(input.baseDir, prior.tag, priorName);
          const baseSha256 = (await hashFile(basePath)).sha256;
          if (deltas.some((delta) => delta.baseSha256 === baseSha256)) continue;
          const label = `${file} from ${prior.tag}`;
          let patch: Buffer;
          try {
            const maxPatchBytes = Math.floor((target.length * MAX_DELTA_PERCENT) / 100);
            ({ patch } = await createG2dtPatch(await readFile(basePath), target, { maxPatchBytes }));
          } catch (error) {
            if (!(error instanceof DeltaTooLargeError)) throw error;
            log(`delta skipped: ${label}: ${error.message} (limit ${MAX_DELTA_PERCENT}% of ${target.length})`);
            continue;
          }
          const name = validateSafeAssetFileName(`${file}.from-${prior.tag}.g2dt`);
          const patchPath = join(input.dir, name);
          // A full disk would fail the release, and a release does not need its patches.
          if ((await (input.freeBytes ?? freeDiskBytes)(input.dir)) < patch.length + target.length + PATCH_RESERVE_BYTES) {
            log(`delta skipped: ${label}: not enough free disk space`);
            continue;
          }
          await writeFile(patchPath, patch);
          const delta: DeltaDescriptor = {
            baseSha256,
            fromVersion: prior.tag,
            patchSha256: (await hashFile(patchPath)).sha256,
            patchSize: patch.length,
            targetSha256: digest.sha256,
            targetSize: digest.size,
            toVersion: input.releaseTag,
            url: `${input.downloadBase}/${encodeURIComponent(name)}`,
          };
          // The applier Desktop ships must rebuild the exact file; anything else fails the release.
          const rebuilt = join(scratch, "rebuilt");
          await applyG2dtPatch({ basePath, patchPath, outPath: rebuilt, pins: delta });
          await rm(rebuilt);
          deltas.push(delta);
          written.push(name);
          log(`delta written: ${label}: ${patch.length} of ${target.length} bytes`);
        }
      }
      if (deltas.length === 0) continue;
      const name = deltaManifestFileName(platform);
      await writeFile(join(input.dir, name), `${signDeltaManifest(input, platform, deltas)}\n`, "utf8");
      written.push(name);
    }
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
  return written;
}

function signDeltaManifest(input: WriteReleaseDeltasInput, platform: string, deltas: readonly DeltaDescriptor[]): string {
  const manifest: UnsignedDeltaManifest = {
    schemaVersion: 1,
    toVersion: input.releaseTag,
    channel: input.channel,
    platform,
    serial: desktopFeedSerial(input.builtAt),
    // As long as the Desktop feed: the manifest is never signed again.
    expiresAt: desktopFeedExpiresAt(input.builtAt),
    deltas,
  };
  const payload = deltaManifestPayload(manifest);
  const text = serializeDeltaManifest({
    ...manifest,
    ed25519Signature: signEd25519Base64(payload, input.ed25519PrivateKeyPem),
    ...(input.mldsa65 !== undefined
      ? { mldsa65Signature: signMlDsa65Base64(payload, input.mldsa65.privateKeyPem, DELTA_MANIFEST_MLDSA65_CONTEXT) }
      : {}),
  });
  // Read back as every client will, under each key on its own.
  const published = parseDeltaManifest(JSON.parse(text));
  for (const key of input.ed25519PublicKeysPem) {
    verifyDeltaManifest(published, {
      ed25519KeysPem: [key],
      mldsa65KeyPem: input.mldsa65?.publicKeyPem ?? null,
      requireMldsa65: input.mldsa65 !== undefined,
    });
  }
  checkDeltaManifestTarget(published, { toVersion: input.releaseTag, platform, now: Date.parse(input.builtAt) });
  return text;
}

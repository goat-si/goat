import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { checkEntitlementsProblems, checkInfoPlistProblems, parseXmlPlist } from "./verify-release-artifacts.ts";
import { buildMinimalElfBuffer, buildMinimalMachOBuffer, buildMinimalNsisPeBuffer, buildMinimalPeBuffer, inspectElfArch, inspectMachOArch, inspectNsisInstaller, inspectPeMachine, publicKeyPemSha256, readBundledPublicKeySha256 } from "./verify-binary-format.ts";
import { makeValidInfoPlistXml, VALID_ENTITLEMENTS_XML } from "./verify-release-test-fixtures.ts";

const TEST_SHA = "0123456789abcdef0123456789abcdef01234567";
const NIGHTLY_VERSION = "0.2.0-nightly.20261203.1";
const STABLE_VERSION = "0.2.0";

describe("XML plist, binary format, and bundled public key validators", () => {
  it("validates CFBundleIdentifier, metadata, entitlements, ELF, PE, NSIS, Mach-O, and bundled public key", async () => {
    const parsed = parseXmlPlist(makeValidInfoPlistXml(NIGHTLY_VERSION, TEST_SHA, "si.goat.goat2.nightly")) as Record<string, unknown>;
    assert.deepEqual(checkInfoPlistProblems(parsed, { version: NIGHTLY_VERSION, sha: TEST_SHA, bundleId: "si.goat.goat2.nightly" }), []);
    const badInfo = checkInfoPlistProblems(
      { CFBundleIdentifier: "si.goat.goat2.nightly", CFBundleShortVersionString: "0.0.1", GOAT2Commit: "deadbeef", GOAT2Dirty: true, NSCameraUsageDescription: "cam" },
      { version: STABLE_VERSION, sha: TEST_SHA, bundleId: "si.goat.goat2" },
    );
    assert.equal(badInfo.length, 6);
    assert.deepEqual(checkEntitlementsProblems(parseXmlPlist(VALID_ENTITLEMENTS_XML) as Record<string, unknown>), []);
    assert.equal(
      checkEntitlementsProblems({
        "com.apple.security.device.audio-input": false,
        "com.apple.security.device.camera": true,
        "com.apple.security.cs.disable-library-validation": true,
      }).length,
      3,
    );
    assert.throws(() => parseXmlPlist("<not-plist/>"));

    const work = await mkdtemp(join(tmpdir(), "goat2-binfmt-"));
    try {
      await writeFile(join(work, "elf-x64"), buildMinimalElfBuffer("x64"));
      await writeFile(join(work, "elf-arm64"), buildMinimalElfBuffer("arm64"));
      assert.deepEqual(await inspectElfArch(join(work, "elf-x64")), { ok: true, arch: "x64" });
      assert.deepEqual(await inspectElfArch(join(work, "elf-arm64")), { ok: true, arch: "arm64" });

      await writeFile(join(work, "pe-x86"), buildMinimalPeBuffer("x86"));
      await writeFile(join(work, "pe-x64"), buildMinimalPeBuffer("x64"));
      await writeFile(join(work, "pe-arm64"), buildMinimalPeBuffer("arm64"));
      await writeFile(join(work, "mz-4bytes"), Buffer.from([0x4d, 0x5a, 0x90, 0x00]));
      assert.deepEqual(await inspectPeMachine(join(work, "pe-x86")), { ok: true, machine: "x86" });
      assert.deepEqual(await inspectPeMachine(join(work, "pe-x64")), { ok: true, machine: "x64" });
      assert.deepEqual(await inspectPeMachine(join(work, "pe-arm64")), { ok: true, machine: "arm64" });
      assert.equal((await inspectPeMachine(join(work, "mz-4bytes"))).ok, false);

      await writeFile(join(work, "nsis.exe"), buildMinimalNsisPeBuffer("x86"));
      assert.equal((await inspectNsisInstaller(join(work, "nsis.exe"))).ok, true);
      assert.equal((await inspectNsisInstaller(join(work, "pe-x64"))).ok, false);
      assert.equal((await inspectNsisInstaller(join(work, "mz-4bytes"))).ok, false);

      await writeFile(join(work, "macho-arm64"), buildMinimalMachOBuffer("arm64"));
      await writeFile(join(work, "macho-univ"), buildMinimalMachOBuffer("universal"));
      await writeFile(join(work, "macho-x64"), buildMinimalMachOBuffer("x64"));
      assert.deepEqual(await inspectMachOArch(join(work, "macho-arm64")), { ok: true, format: "macho64" });
      assert.deepEqual(await inspectMachOArch(join(work, "macho-univ")), { ok: true, format: "fat" });
      assert.equal((await inspectMachOArch(join(work, "macho-x64"))).ok, false);

      const { publicKey } = generateKeyPairSync("ed25519");
      const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
      const pubPath = join(work, "release-public-key.pem");
      await writeFile(pubPath, pubPem, "utf8");
      const readKey = await readBundledPublicKeySha256(pubPath);
      assert.equal(readKey.present, true);
      if (readKey.present) assert.equal(readKey.sha256, publicKeyPemSha256(pubPem));
      assert.deepEqual(await readBundledPublicKeySha256(join(work, "missing.pem")), { present: false });
      await symlink(pubPath, join(work, "key-link.pem"));
      await assert.rejects(() => readBundledPublicKeySha256(join(work, "key-link.pem")), /regular non-symlink/u);
      await writeFile(join(work, "bad.pem"), "not a pem", "utf8");
      await assert.rejects(() => readBundledPublicKeySha256(join(work, "bad.pem")));
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

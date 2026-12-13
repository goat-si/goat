// node --test scripts/release/verify-phone-sidecar-abi.test.ts
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { buildSyntheticElfWithVerneed } from "./verify-abi-floor.ts";
import { parseSidecarPins, verifySidecarArchive, type SidecarLinuxPin } from "./verify-phone-sidecar-abi.ts";

const repoRoot = fileURLToPath(new URL("../../", import.meta.url));
const scratch = await mkdtemp(join(tmpdir(), "goat2-sidecar-abi-test-"));
after(() => rm(scratch, { recursive: true, force: true }));

async function sidecarArchive(label: string, glibc: readonly string[]): Promise<{ path: string; pin: SidecarLinuxPin }> {
  const root = join(scratch, label);
  const payload = join(root, "agent-iphone-test-linux-x86_64");
  await mkdir(payload, { recursive: true });
  await writeFile(join(payload, "agent-iphone"), buildSyntheticElfWithVerneed({ arch: "x64", neededLibs: ["libc.so.6"], versionsByLib: { "libc.so.6": glibc } }), { mode: 0o755 });
  const path = join(scratch, `${label}.tar.gz`);
  execFileSync("tar", ["-czf", path, "-C", root, "agent-iphone-test-linux-x86_64"]);
  const sha256 = createHash("sha256").update(await readFile(path)).digest("hex");
  return { path, pin: { constName: "LINUX_X86_64", name: `${label}.tar.gz`, sha256, arch: "x64" } };
}

describe("verify-phone-sidecar-abi", () => {
  it("reads both pinned Linux archives from pin.rs", async () => {
    const pins = parseSidecarPins(await readFile(join(repoRoot, "crates/goat2-phone/src/pin.rs"), "utf8"));
    assert.match(pins.tag, /^v\d+\.\d+\.\d+/u);
    assert.ok(pins.downloadBase.startsWith("https://github.com/goat-si/agent-iphone-releases/"));
    assert.deepEqual(pins.linux.map((p) => [p.constName, p.arch]), [["LINUX_X86_64", "x64"], ["LINUX_ARM64", "arm64"]]);
    for (const pin of pins.linux) {
      assert.ok(pin.name.includes(pins.tag), pin.name);
      assert.match(pin.sha256, /^[0-9a-f]{64}$/u);
    }
  });

  it("fails closed when a Linux descriptor is unpinned", () => {
    const source = `pub const RELEASE_DOWNLOAD_BASE_URL: &str = "https://x";
pub const RELEASE_TAG: &str = "v1.0.0";
pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor { name: "a.tar.gz", sha256: None };`;
    assert.throws(() => parseSidecarPins(source), /LINUX_X86_64 needs a name and a pinned sha256/u);
  });

  it("rejects a sidecar that needs GLIBC_2.39 like v0.1.0-alpha.14 (#5820)", async () => {
    const { path, pin } = await sidecarArchive("jammy-broken", ["GLIBC_2.2.5", "GLIBC_2.38", "GLIBC_2.39"]);
    const result = await verifySidecarArchive(path, pin);
    assert.equal(result.ok, false);
    assert.match(result.ok ? "" : result.error, /GLIBC_2\.39 \(libc\.so\.6\) exceeds max GLIBC 2\.28/u);
  });

  it("accepts a sidecar built on the floor and refuses a SHA-256 mismatch", async () => {
    const { path, pin } = await sidecarArchive("floor-ok", ["GLIBC_2.2.5", "GLIBC_2.28"]);
    assert.deepEqual(await verifySidecarArchive(path, pin), { ok: true, maxGlibc: "2.28" });
    const tampered = await verifySidecarArchive(path, { ...pin, sha256: "0".repeat(64) });
    assert.equal(tampered.ok, false);
    assert.match(tampered.ok ? "" : tampered.error, /SHA-256 mismatch/u);
  });
});

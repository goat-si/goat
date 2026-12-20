import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { existsSync } from "node:fs";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { gzipSync } from "node:zlib";

const repoRoot = join(import.meta.dirname, "..", "..");
const installScriptPath = join(repoRoot, "pen", "install", "install.sh");
const serverInstallScriptPath = join(repoRoot, "scripts", "install-goat2-server.sh");
const releasePublicKeyPath = join(repoRoot, "apps", "desktop", "resources", "release-public-key.pem");

function currentPenTarget(): { readonly os: string; readonly arch: string } {
  const os = process.platform === "darwin" ? "darwin" : "linux";
  const arch = process.arch === "arm64" ? "arm64" : "amd64";
  return { os, arch };
}

function spkiBase64Line(pem: string): string {
  const lines = pem.trim().split(/\r?\n/);
  assert.equal(lines.length, 3, "expected 3-line SPKI PEM public key");
  return lines[1]!;
}

function runSh(
  scriptPath: string,
  env: Record<string, string>,
): Promise<{ readonly status: number | null; readonly stdout: string; readonly stderr: string }> {
  return new Promise((resolve, reject) => {
    const child = spawn("sh", [scriptPath], { env, timeout: 30_000 });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: Buffer) => { stdout += chunk.toString("utf8"); });
    child.stderr.on("data", (chunk: Buffer) => { stderr += chunk.toString("utf8"); });
    child.on("error", reject);
    child.on("close", (status) => resolve({ status, stdout, stderr }));
  });
}

describe("pen/install/install.sh pinned Ed25519 signature verification", () => {
  it("pins the exact release Ed25519 public key in parity with install-goat2-server.sh and passes sh -n", async () => {
    const [penScript, serverScript, releasePem] = await Promise.all([
      readFile(installScriptPath, "utf8"),
      readFile(serverInstallScriptPath, "utf8"),
      readFile(releasePublicKeyPath, "utf8"),
    ]);
    const pinnedLine = spkiBase64Line(releasePem);
    assert.ok(penScript.includes(pinnedLine), "pen/install/install.sh must pin release-public-key.pem");
    assert.ok(serverScript.includes(pinnedLine), "scripts/install-goat2-server.sh must pin release-public-key.pem");
    assert.ok(!/PUBLIC_KEY|KEY_OVERRIDE/u.test(penScript), "pen/install/install.sh must never accept a runtime key override");

    const syntax = spawnSync("sh", ["-n", installScriptPath], { encoding: "utf8" });
    assert.equal(syntax.status, 0, syntax.stderr);
  });

  it("verifies valid signatures and fails closed on tampered, forged, malformed, missing, and no-verifier cases", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-pen-install-trust-"));
    const routes = new Map<string, { status: number; body: Buffer }>();
    const server: Server = createServer((req, res) => {
      const route = routes.get(req.url ?? "");
      if (route === undefined) {
        res.writeHead(404).end("not found");
        return;
      }
      res.writeHead(route.status).end(route.body);
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const addr = server.address();
    assert.ok(addr !== null && typeof addr === "object");
    const origin = `http://127.0.0.1:${String(addr.port)}`;

    try {
      const { os, arch } = currentPenTarget();
      const version = "0.0.0-test";
      const binName = "goat2-pen";
      const archiveName = `${binName}-${os}-${arch}.gz`;
      const stubBin = Buffer.from("#!/bin/sh\nexit 0\n", "utf8");
      const archiveBytes = gzipSync(stubBin);
      const archiveSha = createHash("sha256").update(archiveBytes).digest("hex");
      const validSums = Buffer.from(`${archiveSha}  ${archiveName}\n`, "utf8");

      const trusted = generateKeyPairSync("ed25519");
      const attacker = generateKeyPairSync("ed25519");
      const trustedPem = trusted.publicKey.export({ type: "spki", format: "pem" }).toString();
      const prodPin = spkiBase64Line(await readFile(releasePublicKeyPath, "utf8"));
      const testPin = spkiBase64Line(trustedPem);

      const rawTemplate = await readFile(installScriptPath, "utf8");
      const rendered = rawTemplate
        .replaceAll("__PEN_RELAY__", origin)
        .replaceAll("__PEN_RELAYS__", origin)
        .replaceAll("__PEN_VERSION__", version)
        .replaceAll("__PEN_BIN__", binName)
        .replaceAll(prodPin, testPin);
      const testInstallerPath = join(dir, "install.sh");
      await writeFile(testInstallerPath, rendered, { mode: 0o755 });

      const validSig = Buffer.from(`${sign(null, validSums, trusted.privateKey).toString("base64")}\n`, "utf8");
      const forgedSig = Buffer.from(`${sign(null, validSums, attacker.privateKey).toString("base64")}\n`, "utf8");

      const baseRoute = `/dl/${version}`;
      const runCase = async (name: string, extraPathDir?: string) => {
        const home = join(dir, `home-${name}`);
        await mkdir(home, { recursive: true });
        const pathValue = extraPathDir ? `${extraPathDir}:${process.env.PATH ?? "/usr/bin:/bin"}` : (process.env.PATH ?? "/usr/bin:/bin");
        const res = await runSh(testInstallerPath, {
          HOME: home,
          TMPDIR: home,
          PATH: pathValue,
          GOAT2_PEN_NO_MODIFY_PATH: "1",
        });
        return { ...res, installedBin: join(home, ".local", "bin", binName) };
      };

      // 1. Valid signature installs cleanly.
      routes.set(`${baseRoute}/${archiveName}`, { status: 200, body: archiveBytes });
      routes.set(`${baseRoute}/SHA256SUMS`, { status: 200, body: validSums });
      routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: validSig });
      const okRun = await runCase("valid");
      assert.equal(okRun.status, 0, okRun.stderr);
      assert.equal(existsSync(okRun.installedBin), true);

      // 2. Tampered SHA256SUMS (even trailing newline) fails closed before installing.
      routes.set(`${baseRoute}/SHA256SUMS`, { status: 200, body: Buffer.concat([validSums, Buffer.from("\n")]) });
      const tamperedRun = await runCase("tampered");
      assert.notEqual(tamperedRun.status, 0);
      assert.match(tamperedRun.stderr, /SHA256SUMS signature verification failed/u);
      assert.equal(existsSync(tamperedRun.installedBin), false);

      // 3. Forged signature from untrusted key fails closed before installing.
      routes.set(`${baseRoute}/SHA256SUMS`, { status: 200, body: validSums });
      routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: forgedSig });
      const forgedRun = await runCase("forged");
      assert.notEqual(forgedRun.status, 0);
      assert.match(forgedRun.stderr, /SHA256SUMS signature verification failed/u);
      assert.equal(existsSync(forgedRun.installedBin), false);

      // 4. Malformed / truncated SHA256SUMS.sig fails closed with invalid diagnostic.
      routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: Buffer.from("not-a-valid-signature\n") });
      const malformedRun = await runCase("malformed");
      assert.notEqual(malformedRun.status, 0);
      assert.match(malformedRun.stderr, /invalid SHA256SUMS\.sig/u);
      assert.equal(existsSync(malformedRun.installedBin), false);

      // 5. Missing SHA256SUMS.sig (HTTP 404) fails closed before downloading/installing binary.
      routes.delete(`${baseRoute}/SHA256SUMS.sig`);
      const missingRun = await runCase("missing");
      assert.notEqual(missingRun.status, 0);
      assert.match(missingRun.stderr, /SHA256SUMS\.sig download failed/u);
      assert.equal(existsSync(missingRun.installedBin), false);

      // 6. Missing verifier tool (LibreSSL openssl + python3 without cryptography) fails closed with clear diagnostic.
      routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: validSig });
      const fakeBinDir = join(dir, "fake-no-verifier");
      await mkdir(fakeBinDir, { recursive: true });
      await writeFile(join(fakeBinDir, "openssl"), "#!/bin/sh\necho 'LibreSSL 3.3.6'\n", { mode: 0o755 });
      await writeFile(join(fakeBinDir, "python3"), "#!/bin/sh\nexit 2\n", { mode: 0o755 });
      await chmod(join(fakeBinDir, "openssl"), 0o755);
      await chmod(join(fakeBinDir, "python3"), 0o755);
      const noVerifierRun = await runCase("no-verifier", fakeBinDir);
      assert.notEqual(noVerifierRun.status, 0);
      assert.match(noVerifierRun.stderr, /OpenSSL 3\+ or Python 3 with the cryptography package/u);
      assert.equal(existsSync(noVerifierRun.installedBin), false);

      // 7. Python fallback path (LibreSSL openssl + real python3 with cryptography) if available on host.
      const pyProbe = spawnSync("python3", ["-I", "-c", "import cryptography"], { encoding: "utf8" });
      if (pyProbe.status === 0) {
        const fakeLibreDir = join(dir, "fake-libressl");
        await mkdir(fakeLibreDir, { recursive: true });
        await writeFile(join(fakeLibreDir, "openssl"), "#!/bin/sh\necho 'LibreSSL 3.3.6'\n", { mode: 0o755 });
        const pyValid = await runCase("py-valid", fakeLibreDir);
        assert.equal(pyValid.status, 0, pyValid.stderr);
        assert.equal(existsSync(pyValid.installedBin), true);

        routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: forgedSig });
        const pyForged = await runCase("py-forged", fakeLibreDir);
        assert.notEqual(pyForged.status, 0);
        assert.match(pyForged.stderr, /SHA256SUMS signature verification failed/u);
        assert.equal(existsSync(pyForged.installedBin), false);
      }
    } finally {
      server.close();
      await rm(dir, { recursive: true, force: true });
    }
  });
});

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign, verify } from "node:crypto";
import { existsSync } from "node:fs";
import { chmod, mkdir, mkdtemp, readdir, readFile, readlink, rm, symlink, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { gunzipSync, gzipSync } from "node:zlib";

const repoRoot = join(import.meta.dirname, "..", "..");
const installScriptPath = join(repoRoot, "pen", "install", "install.sh");
const serverInstallScriptPath = join(repoRoot, "scripts", "install-goat2-server.sh");
// What the system ships, without Homebrew: LibreSSL and a Python without cryptography on macOS.
const systemPath = "/usr/bin:/bin:/usr/sbin:/sbin";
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
    const requests: string[] = [];
    const server: Server = createServer((req, res) => {
      requests.push(req.url ?? "");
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
      const binName = "goat2-pen-rust";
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
        .replaceAll(prodPin, testPin);
      const testInstallerPath = join(dir, "install.sh");
      await writeFile(testInstallerPath, rendered, { mode: 0o755 });

      const validSig = Buffer.from(`${sign(null, validSums, trusted.privateKey).toString("base64")}\n`, "utf8");
      const forgedSig = Buffer.from(`${sign(null, validSums, attacker.privateKey).toString("base64")}\n`, "utf8");

      const baseRoute = `/dl/${version}`;
      const runCase = async (name: string, extraPathDir?: string, basePath = process.env.PATH ?? "/usr/bin:/bin") => {
        const home = join(dir, `home-${name}`);
        await mkdir(home, { recursive: true });
        const pathValue = extraPathDir ? `${extraPathDir}:${basePath}` : basePath;
        requests.length = 0;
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
      // Invites and installed commands say goat2-pen: a link, so a service it installs names goat2-pen-rust.
      assert.equal(await readlink(join(okRun.installedBin, "..", "goat2-pen")), binName);
      assert.match(okRun.stdout, /Next: \S*goat2-pen login/u);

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

      // 6. No verifier at all (LibreSSL openssl, python3 without cryptography, no perl) fails closed with a clear diagnostic.
      routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: validSig });
      const fakeBinDir = join(dir, "fake-no-verifier");
      await mkdir(fakeBinDir, { recursive: true });
      await writeFile(join(fakeBinDir, "openssl"), "#!/bin/sh\necho 'LibreSSL 3.3.6'\n", { mode: 0o755 });
      await writeFile(join(fakeBinDir, "python3"), "#!/bin/sh\nexit 2\n", { mode: 0o755 });
      await chmod(join(fakeBinDir, "openssl"), 0o755);
      await chmod(join(fakeBinDir, "python3"), 0o755);
      // A PATH of its own: a stand-in in front of the system's would leave its perl in reach.
      const toolsDir = join(dir, "tools");
      await mkdir(toolsDir, { recursive: true });
      for (const tool of ["awk", "cat", "chmod", "cmp", "curl", "cut", "grep", "gunzip", "gzip", "mkdir", "mktemp", "mv", "rm", "sh", "sha256sum", "sha512sum", "tr", "uname", "wc"]) {
        const found = spawnSync("sh", ["-c", "command -v " + tool], { encoding: "utf8", env: { PATH: systemPath } }).stdout.trim();
        if (found.startsWith("/")) await symlink(found, join(toolsDir, tool));
      }
      // macOS before 15 has only shasum, itself a Perl script, so SHA-256 comes from a stand-in the refusal never reaches.
      if (!existsSync(join(toolsDir, "sha256sum"))) await writeFile(join(toolsDir, "sha256sum"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
      const noVerifierRun = await runCase("no-verifier", fakeBinDir, toolsDir);
      assert.notEqual(noVerifierRun.status, 0);
      assert.match(noVerifierRun.stderr, /requires OpenSSL 3\+, Python 3 with the cryptography package, or 64-bit Perl 5/u);
      assert.equal(existsSync(noVerifierRun.installedBin), false);

      // 7. Built-in Perl verifier: LibreSSL and a python3 without cryptography, one that crashes, and one that says
      // nothing. The system PATH alone comes first; there macOS needs the built-in verifier and Linux may have OpenSSL 3.
      const signedOther = Buffer.from(`${sign(null, Buffer.from("other\n"), trusted.privateKey).toString("base64")}\n`, "utf8");
      const s = BigInt("0x" + Buffer.from(sign(null, validSums, trusted.privateKey).subarray(32)).reverse().toString("hex"));
      const order = 2n ** 252n + 27742317777372353535851937790883648493n;
      const nonCanonical = Buffer.concat([
        sign(null, validSums, trusted.privateKey).subarray(0, 32),
        Buffer.from((s + order).toString(16).padStart(64, "0"), "hex").reverse(),
      ]);
      const offCurve = Buffer.concat([Buffer.from("02".padEnd(64, "0"), "hex"), sign(null, validSums, trusted.privateKey).subarray(32)]);
      const line = (bytes: Buffer) => Buffer.from(`${bytes.toString("base64")}\n`, "utf8");
      const verdict = /SHA256SUMS signature verification failed/u;
      const refusals: Array<[string, Buffer, Buffer, RegExp]> = [
        ["added byte", Buffer.concat([validSums, Buffer.from("\n")]), validSig, verdict],
        ["truncated", validSums.subarray(0, -1), validSig, verdict],
        ["empty", Buffer.alloc(0), validSig, verdict],
        ["other key", validSums, forgedSig, verdict],
        ["other bytes", validSums, signedOther, verdict],
        ["S + L", validSums, line(nonCanonical), verdict],
        ["R off the curve", validSums, line(offCurve), verdict],
        ["short", validSums, line(Buffer.alloc(63, 1)), /invalid SHA256SUMS\.sig/u],
      ];
      const machines: Array<[string, string | undefined]> = [["system", undefined]];
      for (const [name, python] of [["no-module", "exit 2"], ["crash", "[ \"$2\" = - ] && kill -SEGV $$; exit 0"], ["silent", "exit 0"]] as const) {
        const machineDir = join(dir, "machine-" + name);
        await mkdir(machineDir, { recursive: true });
        await writeFile(join(machineDir, "openssl"), "#!/bin/sh\necho 'LibreSSL 3.3.6'\n", { mode: 0o755 });
        await writeFile(join(machineDir, "python3"), "#!/bin/sh\n" + python + "\n", { mode: 0o755 });
        machines.push([name, machineDir]);
      }
      // cryptography before 3.1 (Ubuntu 20.04 has 2.8) needs a backend argument, and a build may lack Ed25519: neither says
      // anything about the signature. The stand-in package knows the one valid signature, as the real one would.
      const python = spawnSync("sh", ["-c", "python3 -I -c 'import json' && command -v python3"], { encoding: "utf8", env: { PATH: systemPath } });
      if (python.status === 0) {
        for (const [name, load] of [["backend-argument", "return Key()"], ["unsupported", "raise UnsupportedAlgorithm()"]] as const) {
          const machineDir = join(dir, "machine-" + name);
          const primitives = join(machineDir, "lib", "cryptography", "hazmat", "primitives");
          const backends = join(machineDir, "lib", "cryptography", "hazmat", "backends");
          await mkdir(primitives, { recursive: true });
          await mkdir(backends, { recursive: true });
          await writeFile(join(machineDir, "lib", "cryptography", "exceptions.py"), "class InvalidSignature(Exception): pass\nclass UnsupportedAlgorithm(Exception): pass\n");
          await writeFile(join(backends, "__init__.py"), "def default_backend(): return 'backend'\n");
          await writeFile(join(primitives, "serialization.py"), [
            "from cryptography.exceptions import InvalidSignature, UnsupportedAlgorithm",
            "class Key:",
            "  def verify(self, signature, data):",
            "    if signature.hex() != '" + sign(null, validSums, trusted.privateKey).toString("hex") + "' or data.hex() != '" + validSums.toString("hex") + "': raise InvalidSignature()",
            "def load_pem_public_key(data, backend):",
            "  " + load,
            "",
          ].join("\n"));
          await writeFile(join(machineDir, "openssl"), "#!/bin/sh\necho 'LibreSSL 3.3.6'\n", { mode: 0o755 });
          await writeFile(join(machineDir, "python3"), [
            "#!/bin/sh",
            "real=" + python.stdout.trim(),
            '[ "$2" = - ] || exec "$real" "$@"',
            "exec \"$real\" -I -c 'import sys; sys.path.insert(0, \"" + join(machineDir, "lib") + "\"); sys.argv = sys.argv[1:]; exec(sys.stdin.read())' - \"$3\"",
            "",
          ].join("\n"), { mode: 0o755 });
          machines.push([name, machineDir]);
        }
      }
      for (const [machine, machineDir] of machines) {
        routes.set(`${baseRoute}/SHA256SUMS`, { status: 200, body: validSums });
        routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: validSig });
        const good = await runCase(`${machine}-valid`, machineDir, systemPath);
        assert.equal(good.status, 0, machine + ": " + good.stderr);
        assert.equal(existsSync(good.installedBin), true);
        assert.deepEqual(requests, ["SHA256SUMS", "SHA256SUMS.sig", archiveName].map((file) => `${baseRoute}/${file}`));
        for (const [name, sums, signature, message] of refusals) {
          routes.set(`${baseRoute}/SHA256SUMS`, { status: 200, body: sums });
          routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: signature });
          const refused = await runCase(`${machine}-${name.replaceAll(/[^a-z]/giu, "-")}`, machineDir, systemPath);
          assert.notEqual(refused.status, 0, machine + " accepted: " + name);
          assert.match(refused.stderr, message, machine + ": " + name);
          assert.equal(existsSync(refused.installedBin), false);
          assert.equal(requests.some((url) => url.endsWith(".gz")), false, machine + " downloaded the archive: " + name);
        }
      }
      // Signed checksums that do not match the archive.
      const wrongSums = Buffer.from(`${"0".repeat(64)}  ${archiveName}\n`, "utf8");
      routes.set(`${baseRoute}/SHA256SUMS`, { status: 200, body: wrongSums });
      routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: line(sign(null, wrongSums, trusted.privateKey)) });
      const mismatch = await runCase("mismatch", machines[1]![1], systemPath);
      assert.match(mismatch.stderr, /checksum mismatch/u);
      assert.equal(existsSync(mismatch.installedBin), false);
      routes.set(`${baseRoute}/SHA256SUMS`, { status: 200, body: validSums });
      routes.set(`${baseRoute}/SHA256SUMS.sig`, { status: 200, body: validSig });

      // 8. Python fallback path (LibreSSL openssl + real python3 with cryptography) if available on host.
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

describe("pen/scripts/build.sh", () => {
  const targets = ["linux-amd64", "linux-arm64", "darwin-arm64", "windows-amd64.exe", "windows-arm64.exe"];

  it("publishes a release's Rust binaries with signed checksums and filled-in installers, and refuses a wrong one", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-pen-publish-"));
    try {
      const bins = join(dir, "bins");
      const publicDir = join(dir, "public");
      const key = generateKeyPairSync("ed25519");
      const keyFile = join(dir, "key.pem");
      await mkdir(bins);
      await writeFile(keyFile, key.privateKey.export({ type: "pkcs8", format: "pem" }), { mode: 0o600 });
      await writeFile(join(bins, "THIRD-PARTY-NOTICES.txt"), "crate licenses\n");
      const program = "#!/bin/sh\necho 'pen 1.2.3'\n";
      for (const target of targets) await writeFile(join(bins, "goat2-pen-rust-" + target), program, { mode: 0o755 });
      const build = () => spawnSync("sh", [join(repoRoot, "pen", "scripts", "build.sh"), "1.2.3", "https://dl.example", "https://two.example"], {
        encoding: "utf8",
        env: { PATH: process.env.PATH ?? systemPath, GOAT2_PEN_BINS: bins, GOAT2_PEN_PUBLIC: publicDir, GOAT2_PEN_SIGNING_KEY_FILE: keyFile },
      });

      await writeFile(join(bins, "goat2-pen-rust-linux-arm64"), "another version\n");
      await writeFile(join(bins, "goat2-pen-rust-darwin-arm64"), "another version\n");
      const refused = build();
      assert.equal(refused.status, 1);
      assert.match(refused.stderr, /(?:does not carry version 1\.2\.3|version printed)/u);
      assert.equal(existsSync(join(publicDir, "install.sh")), false);
      for (const target of targets) await writeFile(join(bins, "goat2-pen-rust-" + target), program, { mode: 0o755 });

      const built = build();
      assert.equal(built.status, 0, built.stderr);
      const out = join(publicDir, "dl", "1.2.3");
      const archives = targets.map((target) => "goat2-pen-rust-" + target + ".gz");
      assert.deepEqual((await readdir(out)).toSorted(), [...archives, "NOTICE", "SHA256SUMS", "SHA256SUMS.sig"].toSorted());
      const sums = await readFile(join(out, "SHA256SUMS"));
      assert.ok(verify(null, sums, key.publicKey, Buffer.from(await readFile(join(out, "SHA256SUMS.sig"), "utf8"), "base64")));
      for (const archive of archives) {
        const bytes = await readFile(join(out, archive));
        assert.ok(sums.toString().includes(createHash("sha256").update(bytes).digest("hex") + "  " + archive + "\n"));
        assert.equal(gunzipSync(bytes).toString(), program);
      }
      assert.match(await readFile(join(out, "NOTICE"), "utf8"), /crate licenses/u);
      assert.deepEqual((await readdir(publicDir)).toSorted(), ["dl", "install.ps1", "install.sh"]);
      // A publish that stopped before the installers is finished by running it again; other bytes never replace a version.
      await rm(join(publicDir, "install.sh"));
      const again = build();
      assert.equal(again.status, 0, again.stderr);
      assert.ok(existsSync(join(publicDir, "install.sh")));
      await writeFile(join(bins, "goat2-pen-rust-windows-arm64.exe"), "another build of pen 1.2.3\n");
      const changed = build();
      assert.equal(changed.status, 1);
      assert.match(changed.stderr, /is published already with other files/u);
      await mkdir(join(publicDir, ".publishing"));
      const second = build();
      assert.equal(second.status, 1);
      assert.match(second.stderr, /another publish/u);
      assert.ok(existsSync(join(publicDir, ".publishing")));
      assert.deepEqual(await readFile(join(out, "SHA256SUMS")), sums);
      for (const installer of ["install.sh", "install.ps1"]) {
        const text = await readFile(join(publicDir, installer), "utf8");
        assert.ok(text.includes("https://dl.example https://two.example") && text.includes("1.2.3"));
        assert.doesNotMatch(text, /__PEN_/u);
      }
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("signs with Homebrew's OpenSSL 3 when the openssl on PATH is LibreSSL and python3 has no cryptography", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-pen-openssl-"));
    try {
      const bins = join(dir, "bins");
      const shims = join(dir, "shims");
      const penDir = join(dir, "pen");
      for (const folder of [bins, shims, join(penDir, "scripts")]) await mkdir(folder, { recursive: true });
      const key = generateKeyPairSync("ed25519");
      const keyFile = join(dir, "key.pem");
      await writeFile(keyFile, key.privateKey.export({ type: "pkcs8", format: "pem" }), { mode: 0o600 });
      await writeFile(join(bins, "THIRD-PARTY-NOTICES.txt"), "crate licenses\n");
      for (const target of targets) {
        await writeFile(join(bins, "goat2-pen-rust-" + target), "#!/bin/sh\necho 'pen 1.2.3'\n", { mode: 0o755 });
      }
      const libreSsl = "#!/bin/sh\necho 'LibreSSL 3.3.6'\n";
      await writeFile(join(shims, "openssl"), libreSsl, { mode: 0o755 });
      await writeFile(join(shims, "python3"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });

      // The script as it is, with Homebrew's candidate binaries moved into this test's folder.
      const source = await readFile(join(repoRoot, "pen", "scripts", "build.sh"), "utf8");
      const candidates = [
        "/opt/homebrew/bin/openssl",
        "/opt/homebrew/opt/openssl@3/bin/openssl",
        "/usr/local/bin/openssl",
        "/usr/local/opt/openssl@3/bin/openssl",
      ];
      const moved = (candidate: string) => join(dir, "root", candidate);
      const script = join(penDir, "scripts", "build.sh");
      await writeFile(script, candidates.reduce((text, candidate) => text.replaceAll(candidate, moved(candidate)), source));
      await symlink(join(repoRoot, "pen", "install"), join(penDir, "install"));
      for (const file of ["LICENSE", "NOTICE"]) await symlink(join(repoRoot, file), join(dir, file));

      // An OpenSSL 3 with the two commands the script uses, so this runs on machines without one.
      const openSsl3 = join(dir, "openssl3");
      await writeFile(join(dir, "openssl3.cjs"), [
        'const { readFileSync, writeFileSync } = require("node:fs");',
        'const { sign } = require("node:crypto");',
        "const [command, ...args] = process.argv.slice(2);",
        "const value = (flag) => args[args.indexOf(flag) + 1];",
        'if (command === "version") console.log("OpenSSL 3.5.0 1 Apr 2025");',
        'else if (command === "pkeyutl" && args.includes("-sign") && args.includes("-rawin")) writeFileSync(value("-out"), sign(null, readFileSync(value("-in")), readFileSync(value("-inkey"))));',
        'else if (command === "base64" && args.includes("-A")) process.stdout.write(readFileSync(value("-in")).toString("base64"));',
        "else process.exit(1);",
        "",
      ].join("\n"));
      await writeFile(openSsl3, `#!/bin/sh\nexec '${process.execPath}' '${join(dir, "openssl3.cjs")}' "$@"\n`, { mode: 0o755 });

      const build = (publicDir: string) => spawnSync("sh", [script, "1.2.3", "https://dl.example"], {
        encoding: "utf8",
        env: { PATH: shims + ":" + systemPath, GOAT2_PEN_BINS: bins, GOAT2_PEN_PUBLIC: publicDir, GOAT2_PEN_SIGNING_KEY_FILE: keyFile },
      });
      for (const candidate of candidates) {
        const binPath = moved(candidate);
        const bin = join(binPath, "..");
        const publicDir = join(dir, "public" + candidate.replaceAll("/", "-"));
        await mkdir(bin, { recursive: true });
        // Only the version counts: another program at that path does not sign.
        await writeFile(binPath, libreSsl, { mode: 0o755 });
        const refused = build(publicDir);
        assert.equal(refused.status, 1);
        assert.match(refused.stderr, /signing needs OpenSSL 3\+ or Python 3 with cryptography/u);
        assert.equal(existsSync(join(publicDir, "dl")), false);

        await rm(binPath);
        await symlink(openSsl3, binPath);
        const built = build(publicDir);
        assert.equal(built.status, 0, candidate + ": " + built.stderr);
        const out = join(publicDir, "dl", "1.2.3");
        const signature = Buffer.from(await readFile(join(out, "SHA256SUMS.sig"), "utf8"), "base64");
        assert.ok(verify(null, await readFile(join(out, "SHA256SUMS")), key.publicKey, signature));
        await rm(binPath);
      }
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});

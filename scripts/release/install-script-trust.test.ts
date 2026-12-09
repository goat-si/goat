import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash, createPublicKey, generateKeyPairSync, sign } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

// install-goat2-server.ps1 trusts a SHA256SUMS only when a pinned GOAT 2 release key signed it, and follows downloads
// only to https on other hosts (issue #4762). The PowerShell cases run with pwsh (GOAT2_PWSH or pwsh on PATH).

const repoRoot = join(import.meta.dirname, "..", "..");
const scriptPath = join(repoRoot, "scripts", "install-goat2-server.ps1");

function findPwsh(): string | null {
  const fromEnv = process.env["GOAT2_PWSH"];
  if (fromEnv !== undefined && existsSync(fromEnv)) return fromEnv;
  const probe = spawnSync("pwsh", ["-NoProfile", "-Command", "1"], { encoding: "utf8" });
  return probe.status === 0 ? "pwsh" : null;
}
const pwsh = findPwsh();
const needsPwsh = pwsh === null ? "pwsh is not installed (set GOAT2_PWSH)" : false;

/** The installer's trust functions alone: from the pinned keys to the end of Get-ReleaseText. */
async function trustSnippet(): Promise<string> {
  const script = await readFile(scriptPath, "utf8");
  const start = script.indexOf("$releaseEd25519Keys = ");
  const endFn = script.indexOf("function Get-ReleaseText");
  const end = script.indexOf("\n}\n", endFn) + 3;
  assert.ok(start > 0 && endFn > start && end > endFn, "install-goat2-server.ps1 keeps its trust functions together");
  return "function Fail([string]$message) { throw \"goat2 install: $message\" }\n" + script.slice(start, end);
}

/** Runs pwsh without blocking this process, so a mirror served from this test keeps answering. */
function runPwsh(command: string, env: Record<string, string> = {}): Promise<{ status: number | null; stdout: string; stderr: string }> {
  return new Promise((done, failed) => {
    const child = spawn(pwsh as string, ["-NoProfile", "-NonInteractive", "-Command", command], {
      env: { PATH: process.env["PATH"] ?? "/usr/bin:/bin", HOME: process.env["HOME"] ?? tmpdir(), NO_COLOR: "1", ...env },
      timeout: 120_000,
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: Buffer) => { stdout += chunk.toString("utf8"); });
    child.stderr.on("data", (chunk: Buffer) => { stderr += chunk.toString("utf8"); });
    child.on("error", failed);
    child.on("close", (status) => done({ status, stdout, stderr }));
  });
}

function rawPublicKey(pem: string): Buffer {
  return createPublicKey(pem).export({ type: "spki", format: "der" }).subarray(12);
}

describe("install-goat2-server.ps1 release trust (issue #4762)", () => {
  it("pins the release key Desktop bundles and goat2-host compiles in", async () => {
    const script = await readFile(scriptPath, "utf8");
    const pinned = /\$releaseEd25519Keys = @\('([A-Za-z0-9+/=]+)'/u.exec(script)?.[1];
    const pem = await readFile(join(repoRoot, "apps", "desktop", "resources", "release-public-key.pem"), "utf8");
    assert.equal(pinned, rawPublicKey(pem).toString("base64"));
    assert.equal(script.includes("Invoke-WebRequest"), false, "every download goes through Invoke-ReleaseDownload");
  });

  it("verifies Ed25519 like RFC 8032 and node", { skip: needsPwsh }, async () => {
    const vectors: Array<{ pk: string; msg: string; sig: string; ok: boolean }> = [
      // RFC 8032 section 7.1, TEST 1 and TEST 2.
      {
        pk: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        msg: "",
        sig: "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ok: true,
      },
      {
        pk: "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        msg: "72",
        sig: "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        ok: true,
      },
    ];
    for (let i = 0; i < 3; i += 1) {
      const { publicKey, privateKey } = generateKeyPairSync("ed25519");
      const msg = createHash("sha256").update(String(i)).digest("hex") + "  goat2-host-windows-x64.zip\n";
      const sig = sign(null, Buffer.from(msg), privateKey);
      const pk = publicKey.export({ type: "spki", format: "der" }).subarray(12);
      vectors.push({ pk: pk.toString("hex"), msg: Buffer.from(msg).toString("hex"), sig: sig.toString("hex"), ok: true });
      vectors.push({ pk: pk.toString("hex"), msg: Buffer.from(msg + "x").toString("hex"), sig: sig.toString("hex"), ok: false });
      const flipped = Buffer.from(sig); flipped[5] = (flipped[5] ?? 0) ^ 1;
      vectors.push({ pk: pk.toString("hex"), msg: Buffer.from(msg).toString("hex"), sig: flipped.toString("hex"), ok: false });
      // S + L: the same point, a non-canonical scalar, refused.
      const s = BigInt("0x" + Buffer.from(sig.subarray(32)).reverse().toString("hex"));
      const L = 2n ** 252n + 27742317777372353535851937790883648493n;
      const big = Buffer.from((s + L).toString(16).padStart(64, "0"), "hex").reverse();
      vectors.push({ pk: pk.toString("hex"), msg: Buffer.from(msg).toString("hex"), sig: Buffer.concat([sig.subarray(0, 32), big]).toString("hex"), ok: false });
    }
    // A key that is not a curve point and truncated input.
    vectors.push({ pk: "ff".repeat(32), msg: "", sig: vectors[0]!.sig, ok: false });
    vectors.push({ pk: vectors[0]!.pk, msg: "", sig: vectors[0]!.sig.slice(0, 126), ok: false });
    const dir = await mkdtemp(join(tmpdir(), "goat2-ps1-ed25519-"));
    try {
      const casesPath = join(dir, "cases.json");
      await writeFile(casesPath, JSON.stringify(vectors));
      const hex = "function FromHex([string]$h) { if ($h.Length -eq 0) { return ,([byte[]]@()) }; [byte[]]($h -split '(..)' | Where-Object { $_ } | ForEach-Object { [Convert]::ToByte($_, 16) }) }";
      const run = await runPwsh((await trustSnippet()) + "\n" + hex + "\n" +
        "$cases = Get-Content -Raw -LiteralPath '" + casesPath + "' | ConvertFrom-Json\n" +
        "($cases | ForEach-Object { [bool](Test-Ed25519Signature (FromHex $_.msg) (FromHex $_.sig) (FromHex $_.pk)) }) -join ','");
      assert.equal(run.status, 0, run.stderr);
      assert.deepEqual(run.stdout.trim().split(","), vectors.map((v) => (v.ok ? "True" : "False")));
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("accepts SHA256SUMS signed by any key of its ring (rotation) and nothing else", { skip: needsPwsh }, async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-ps1-sums-"));
    try {
      const sums = Buffer.from("00".repeat(32) + "  goat2-host-windows-x64.zip\n");
      const signer = generateKeyPairSync("ed25519");
      const other = generateKeyPairSync("ed25519");
      const raw = (key: typeof signer.publicKey) => key.export({ type: "spki", format: "der" }).subarray(12).toString("base64");
      await writeFile(join(dir, "SHA256SUMS"), sums);
      await writeFile(join(dir, "SHA256SUMS.sig"), sign(null, sums, signer.privateKey).toString("base64") + "\n");
      const check = async (ring: readonly string[]) =>
        runPwsh((await trustSnippet()) + "\n$releaseEd25519Keys = @(" + ring.map((k) => "'" + k + "'").join(", ") + ")\n" +
          "Assert-SignedSums '" + join(dir, "SHA256SUMS") + "' '" + join(dir, "SHA256SUMS.sig") + "'; 'accepted'");
      assert.match((await check([raw(other.publicKey), raw(signer.publicKey)])).stdout, /accepted/u);
      const refused = await check([raw(other.publicKey)]);
      assert.notEqual(refused.status, 0);
      assert.match(refused.stderr, /signature verification failed/u);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("follows a release source only to https on another host, like goat2-host", { skip: needsPwsh }, async () => {
    const cases: Array<[string, string, boolean]> = [
      ["https://github.com/a", "https://objects.githubusercontent.com/x?X-Amz-Signature=1", true],
      ["https://github.com/a", "http://objects.githubusercontent.com/x", false],
      ["https://github.com/a", "https://127.0.0.1/x", false],
      ["https://github.com/a", "https://localhost/x", false],
      ["https://github.com/a", "https://app.localhost/x", false],
      ["https://github.com/a", "https://[::1]/x", false],
      ["https://github.com/a", "https://[::ffff:127.0.0.1]/x", false],
      ["https://github.com/a", "https://0.0.0.0/x", false],
      ["https://github.com/a", "https://user:pw@example.com/x", false],
      ["https://github.com/a", "file:///etc/passwd", false],
      ["https://github.com/a", "ftp://example.com/x", false],
      ["http://127.0.0.1:8080/feed.json", "http://127.0.0.1:8080/a.zip", true],
      ["http://127.0.0.1:8080/feed.json", "https://github.com/a.zip", true],
      ["http://127.0.0.1:8080/feed.json", "http://example.com/a.zip", false],
    ];
    const lines = cases.map(([origin, target]) => "[bool](Test-AllowedTarget ([Uri]'" + origin + "') ([Uri]'" + target + "'))");
    const run = await runPwsh((await trustSnippet()) + "\n(@(" + lines.join(", ") + ")) -join ','");
    assert.equal(run.status, 0, run.stderr);
    assert.deepEqual(run.stdout.trim().split(","), cases.map(([, , ok]) => (ok ? "True" : "False")));
    // A remote -BaseUrl over http is refused outright.
    const http = await runPwsh((await trustSnippet()) + "\nAssert-SafeDownloadUrl 'http://example.com/releases'");
    assert.notEqual(http.status, 0);
    assert.match(http.stderr + http.stdout, /unsafe or non-HTTPS download URL/u);
  });

  it("refuses a tampered release before running anything from it", { skip: needsPwsh }, async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-ps1-install-"));
    const routes = new Map<string, { status: number; body?: Buffer; location?: string }>();
    const server: Server = createServer((req, res) => {
      // Like api.github.com: a request without a User-Agent is refused.
      if (req.headers["user-agent"] === undefined) { res.writeHead(403).end(); return; }
      const route = routes.get(req.url ?? "");
      if (route === undefined) { res.writeHead(404).end(); return; }
      res.writeHead(route.status, route.location !== undefined ? { location: route.location } : {}).end(route.body);
    });
    await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
    const address = server.address();
    const port = typeof address === "object" && address !== null ? address.port : 0;
    const origin = "http://127.0.0.1:" + String(port);
    try {
      // An archive whose goat2-host.exe would leave a marker if it ever ran, a SHA256SUMS that matches it, and a
      // signature made by a key that is not a GOAT 2 release key.
      const marker = join(dir, "RAN");
      const zip = Buffer.from("PK-not-really-a-zip " + marker);
      const tag = "goat2-v0.2.0";
      const sums = Buffer.from(createHash("sha256").update(zip).digest("hex") + "  goat2-host-windows-x64.zip\n");
      const { privateKey } = generateKeyPairSync("ed25519");
      const forged = Buffer.from(sign(null, sums, privateKey).toString("base64") + "\n");
      const feed = {
        schemaVersion: 1, tag, channel: "stable",
        sha256sumsUrl: origin + "/r/" + tag + "/SHA256SUMS",
        archives: { "windows-x64": { fileName: "goat2-host-windows-x64.zip", url: origin + "/r/" + tag + "/goat2-host-windows-x64.zip" } },
      };
      routes.set("/feeds/host-latest.json", { status: 200, body: Buffer.from(JSON.stringify(feed)) });
      routes.set("/r/" + tag + "/goat2-host-windows-x64.zip", { status: 200, body: zip });
      routes.set("/r/" + tag + "/SHA256SUMS", { status: 200, body: sums });
      routes.set("/r/" + tag + "/SHA256SUMS.sig", { status: 200, body: forged });
      const install = async (baseUrl: string) =>
        await runPwsh("& '" + scriptPath + "' -BaseUrl '" + baseUrl + "' -NoService -Yes -Prefix '" + join(dir, "prefix") + "' -DataDir '" + join(dir, "data") + "'", {
          LOCALAPPDATA: join(dir, "local"), USERPROFILE: dir, PROCESSOR_ARCHITECTURE: "AMD64",
        });

      const forgedRun = await install(origin + "/feeds/host-latest.json");
      assert.notEqual(forgedRun.status, 0);
      assert.match(forgedRun.stderr + forgedRun.stdout, /SHA256SUMS signature verification failed/u);
      assert.equal(existsSync(marker), false);

      // The same through an explicit -Version, found with the GitHub releases API.
      const asset = (name: string) => ({ name, browser_download_url: origin + "/r/" + tag + "/" + name });
      routes.set("/repos/goat-si/goat2-releases/releases/tags/" + tag, {
        status: 200,
        body: Buffer.from(JSON.stringify({ assets: [asset("goat2-host-windows-x64.zip"), asset("SHA256SUMS"), asset("SHA256SUMS.sig")] })),
      });
      const byVersion = await runPwsh("& '" + scriptPath + "' -Version '" + tag + "' -NoService -Yes -Prefix '" + join(dir, "prefix") + "' -DataDir '" + join(dir, "data") + "'", {
        LOCALAPPDATA: join(dir, "local"), USERPROFILE: dir, PROCESSOR_ARCHITECTURE: "AMD64", GOAT2_GITHUB_API_BASE: origin,
      });
      assert.notEqual(byVersion.status, 0);
      assert.match(byVersion.stderr + byVersion.stdout, /SHA256SUMS signature verification failed/u);
      assert.equal(existsSync(marker), false);

      // No signature at all: refused (HTTP 404 for SHA256SUMS.sig).
      routes.delete("/r/" + tag + "/SHA256SUMS.sig");
      const unsigned = await install(origin + "/feeds/host-latest.json");
      assert.notEqual(unsigned.status, 0);
      assert.match(unsigned.stderr + unsigned.stdout, /SHA256SUMS\.sig answered HTTP 404/u);

      // A redirect from the mirror to plain http on another host is refused before it is requested.
      routes.set("/r/" + tag + "/goat2-host-windows-x64.zip", { status: 302, location: "http://example.com/evil.zip" });
      const redirected = await install(origin + "/feeds/host-latest.json");
      assert.notEqual(redirected.status, 0);
      assert.match(redirected.stderr + redirected.stdout, /redirected to a URL that is not https on another host/u);

      // A remote http -BaseUrl is refused before anything is downloaded.
      const http = await install("http://example.com/releases");
      assert.notEqual(http.status, 0);
      assert.match(http.stderr + http.stdout, /unsafe or non-HTTPS download URL/u);
    } finally {
      server.close();
      await rm(dir, { recursive: true, force: true });
    }
  });
});

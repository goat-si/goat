import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, it } from "node:test";

// The Ed25519 verifier in Perl that install-goat2-server.sh and the Pen 2 install.sh fall back to when a machine has
// neither OpenSSL 3 nor Python cryptography (stock macOS, older Linux). It runs here exactly as the installers hold it.

const repoRoot = join(import.meta.dirname, "..", "..");
const installers = {
  "scripts/install-goat2-server.sh": join(repoRoot, "scripts", "install-goat2-server.sh"),
  "pen/install/install.sh": join(repoRoot, "pen", "install", "install.sh"),
};
const systemPath = "/usr/bin:/bin:/usr/sbin:/sbin";
const L = 2n ** 252n + 27742317777372353535851937790883648493n;
const P = 2n ** 255n - 19n;

async function perlProgram(path: string): Promise<string> {
  const script = await readFile(path, "utf8");
  const parts = script.split(/<<'PERL'[^\n]*\n/u);
  assert.equal(parts.length, 2, path + " holds one built-in Perl verifier");
  const end = parts[1]!.indexOf("\nPERL\n");
  assert.ok(end > 0, path + " ends its Perl verifier with PERL");
  return parts[1]!.slice(0, end + 1);
}

function littleEndian(value: bigint): Buffer {
  return Buffer.from(value.toString(16).padStart(64, "0"), "hex").reverse();
}

function fromLittleEndian(bytes: Buffer): bigint {
  return BigInt("0x" + Buffer.from(bytes).reverse().toString("hex"));
}

const sha512 = spawnSync("sh", ["-c", "command -v sha512sum"], { env: { PATH: systemPath } }).status === 0 ? "sha512sum" : "shasum -a 512";

describe("built-in Ed25519 verifier of the shell installers", () => {
  let dir = "";
  let program = "";
  before(async () => {
    dir = await mkdtemp(join(tmpdir(), "goat2-installer-ed25519-"));
    program = await perlProgram(installers["scripts/install-goat2-server.sh"]);
  });
  after(async () => { await rm(dir, { recursive: true, force: true }); });

  async function run(key: Buffer, message: Buffer, encoded: string, options: { program?: string; hash?: string; env?: Record<string, string> } = {}) {
    const der = Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), key]);
    await writeFile(join(dir, "key.pem"), "-----BEGIN PUBLIC KEY-----\n" + der.toString("base64") + "\n-----END PUBLIC KEY-----\n");
    await writeFile(join(dir, "manifest"), message);
    await writeFile(join(dir, "encoded"), encoded);
    // The installers' own call: the program on stdin, a neutral Perl environment.
    const result = spawnSync("perl", ["-", dir, options.hash ?? sha512], {
      input: options.program ?? program,
      encoding: "utf8",
      env: { PATH: systemPath, PERL5OPT: "", PERL5LIB: "", PERL_USE_UNSAFE_INC: "", PERL_UNICODE: "0", PERLIO: "", ...options.env },
    });
    return { status: result.status, stdout: result.stdout, stderr: result.stderr, accepted: result.status === 0 && result.stdout === "verified\n" };
  }
  const b64 = (hexOrBytes: string | Buffer) => (typeof hexOrBytes === "string" ? Buffer.from(hexOrBytes, "hex") : hexOrBytes).toString("base64");
  const hex = (text: string) => Buffer.from(text, "hex");

  it("is the same program in both installers and loads no module", async () => {
    assert.equal(await perlProgram(installers["pen/install/install.sh"]), program);
    // Debian's perl-base and every macOS have strict; anything else might be missing.
    assert.deepEqual([...program.matchAll(/^\s*(?:use|require)\s+(.+);/gmu)].map((m) => m[1]), ["strict"]);
    const warnings = spawnSync("perl", ["-wc", "-"], { input: program, encoding: "utf8", env: { PATH: systemPath } });
    assert.equal(warnings.stderr.trim(), "- syntax OK");
  });

  it("accepts the RFC 8032 section 7.1 vectors and refuses each with a changed message", async () => {
    const vectors = [
      ["d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "", "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"],
      ["3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c", "72", "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"],
      ["fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025", "af82", "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a"],
    ] as const;
    for (const [key, message, signature] of vectors) {
      const ok = await run(hex(key), hex(message), b64(signature));
      assert.equal(ok.accepted, true, ok.stderr);
      assert.equal((await run(hex(key), Buffer.concat([hex(message), Buffer.from("\n")]), b64(signature))).accepted, false);
    }
  });

  it("agrees with Node on fresh keys and refuses every tampered variant", async () => {
    for (let i = 0; i < 10; i += 1) {
      const { publicKey, privateKey } = generateKeyPairSync("ed25519");
      const key = publicKey.export({ type: "spki", format: "der" }).subarray(12);
      const other = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "der" }).subarray(12);
      const message = i % 2 === 0 ? randomBytes(i * 37) : Buffer.from(createHash("sha256").update(String(i)).digest("hex") + "  goat2-host-darwin-arm64.tar.gz\n");
      const signature = sign(null, message, privateKey);
      const ok = await run(key, message, b64(signature));
      assert.equal(ok.accepted, true, "round " + String(i) + ": " + ok.stderr);
      const flipped = Buffer.from(signature);
      flipped[(i * 11) % 64]! ^= 1 << (i % 8);
      const s = fromLittleEndian(signature.subarray(32));
      const refused: Array<[string, Buffer, Buffer, Buffer]> = [
        ["flipped bit", key, message, flipped],
        ["other key", other, message, signature],
        ["added byte", key, Buffer.concat([message, Buffer.from("\n")]), signature],
        // The same scalar mod L: OpenSSL and RFC 8032 refuse it, a sloppy verifier accepts it.
        ["S + L", key, message, Buffer.concat([signature.subarray(0, 32), littleEndian(s + L)])],
        ["negated R", key, message, Buffer.concat([Buffer.from(signature.subarray(0, 32)).map((b, at) => (at === 31 ? b ^ 0x80 : b)), signature.subarray(32)])],
      ];
      if (message.length > 0) refused.push(["truncated message", key, message.subarray(0, -1), signature]);
      for (const [name, k, m, sig] of refused) {
        const result = await run(k, m, b64(sig));
        assert.equal(result.accepted, false, "round " + String(i) + " accepted " + name);
        assert.equal(result.status, 4, name + ": " + result.stderr);
      }
    }
  });

  it("refuses non-canonical scalars and encodings that are not curve points", async () => {
    const key = hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
    const signature = hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b");
    const empty = Buffer.alloc(0);
    const r = signature.subarray(0, 32);
    const s = signature.subarray(32);
    const badScalars = [L, L + 1n, 2n ** 256n - 1n].map(littleEndian);
    for (const scalar of badScalars) assert.equal((await run(key, empty, b64(Buffer.concat([r, scalar])))).status, 4);
    const signed = (value: bigint) => littleEndian(value + 2n ** 255n);
    const badPoints: Array<[string, Buffer]> = [
      ["y = 2, off the curve", littleEndian(2n)],
      ["y = p", littleEndian(P)],
      ["y = p + 1, the identity again", littleEndian(P + 1n)],
      ["x = 0 with the sign bit", signed(1n)],
      ["y = p - 1 with the sign bit", signed(P - 1n)],
      ["all ones", Buffer.alloc(32, 0xff)],
    ];
    for (const [name, point] of badPoints) {
      assert.equal((await run(point, empty, b64(signature))).status, 4, "public key: " + name);
      assert.equal((await run(key, empty, b64(Buffer.concat([point, s])))).status, 4, "R: " + name);
      // With a public key of the identity and S = 0 the equation holds for R = identity, so only the encoding can refuse.
      const identity = littleEndian(1n);
      assert.equal((await run(identity, empty, b64(Buffer.concat([point, Buffer.alloc(32)])))).accepted, false, "R for the identity: " + name);
    }
    assert.equal((await run(littleEndian(P + 1n), empty, b64(Buffer.concat([littleEndian(1n), Buffer.alloc(32)])))).status, 4);
  });

  it("keeps field arithmetic exact at the largest limbs an operation can receive", async () => {
    const limbsOf = (value: bigint) => Array.from({ length: 15 }, (_, i) => Number((value >> BigInt(17 * i)) & 131071n));
    const valueOf = (limbs: number[]) => limbs.reduce((sum, limb, i) => sum + (BigInt(limb) << BigInt(17 * i)), 0n);
    const top = Array.from({ length: 15 }, (_, i) => (i === 0 ? 131090 : 131071));
    const inputs = [top, limbsOf(0n), limbsOf(1n), limbsOf(P - 1n), limbsOf(P), limbsOf(P + 18n), limbsOf(2n ** 254n), limbsOf(19n)];
    for (let i = 0; i < 12; i += 1) inputs.push(limbsOf(fromLittleEndian(randomBytes(32)) % 2n ** 255n));
    const helpers = program.slice(program.indexOf("sub carry"), program.indexOf("sub power"));
    const script = "use strict;\n" + helpers + "\nmy @in = (" + inputs.map((l) => "[" + l.join(",") + "]").join(",") + ");\n" +
      "for my $f (@in) { for my $g (@in) { for my $r (plus($f, $g), minus($f, $g), mul($f, $g)) {\n" +
      "print join(',', @$r), ' ', unpack('H*', encode($r, 0)), \"\\n\" } } }\n";
    const result = spawnSync("perl", ["-"], { input: script, encoding: "utf8", env: { PATH: systemPath } });
    assert.equal(result.status, 0, result.stderr);
    const lines = result.stdout.trim().split("\n");
    assert.equal(lines.length, inputs.length ** 2 * 3);
    let at = 0;
    for (const f of inputs) for (const g of inputs) {
      const [x, y] = [valueOf(f), valueOf(g)];
      for (const want of [x + y, x - y, x * y]) {
        const [limbs, encoded] = lines[at++]!.split(" ");
        const got = limbs!.split(",").map(Number);
        assert.ok(got.every((limb, i) => Number.isInteger(limb) && limb >= 0 && limb <= (i === 0 ? 131090 : 131071)), limbs);
        assert.equal(encoded, littleEndian(((want % P) + P) % P).toString("hex"));
      }
    }
  });

  it("refuses the forgery that a missing or failing hash tool would allow", async () => {
    // With k = 0 the equation is R = [S]B for any key and message. B itself is R for S = 1.
    const forged = Buffer.concat([hex("58" + "66".repeat(31)), littleEndian(1n)]);
    const key = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "der" }).subarray(12);
    const zeros = "0".repeat(128);
    for (const hash of [sha512, "goat2-no-such-hash", "false", "true", "echo", "echo " + zeros.slice(1), "echo " + "z".repeat(128), "sh -c 'echo " + zeros + "; exit 1'"]) {
      assert.equal((await run(key, Buffer.from("evil\n"), b64(forged), { hash })).status, 4, hash);
    }
    // The control: only a hash tool that lies with a whole digest of zeros gets there, so the cases above test the checks.
    assert.equal((await run(key, Buffer.from("evil\n"), b64(forged), { hash: "echo " + zeros })).accepted, true);
  });

  it("refuses malformed signature text, a broken hash tool and an empty program", async () => {
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const key = publicKey.export({ type: "spki", format: "der" }).subarray(12);
    const message = Buffer.from("manifest\n");
    const good = b64(sign(null, message, privateKey));
    assert.equal((await run(key, message, good)).accepted, true);
    const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    // Same bytes, other unused low bits in the last character.
    const loose = good.slice(0, 85) + alphabet[alphabet.indexOf(good[85]!) + 1]! + "==";
    assert.deepEqual(Buffer.from(loose, "base64"), Buffer.from(good, "base64"));
    for (const text of ["", good.slice(0, 84), good.slice(0, 87), good + "\n", good + "AAAA", loose, "*" + good.slice(1), good.replaceAll("=", "A"), "-".repeat(86) + "=="]) {
      assert.equal((await run(key, message, text)).status, 3, JSON.stringify(text));
    }
    for (const hash of ["false", "echo", "true", "goat2-no-such-hash"]) {
      assert.equal((await run(key, message, good, { hash })).accepted, false, hash);
    }
    assert.equal((await run(key, message, good, { hash: "" })).status, 2);
    // An empty or cut program exits 0 or fails to compile; neither prints the word the installers require.
    assert.equal((await run(key, message, good, { program: "" })).accepted, false);
    assert.equal((await run(key, message, good, { program: program.slice(0, program.length / 2) })).accepted, false);
  });
});

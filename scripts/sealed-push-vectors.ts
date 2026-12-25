// Writes crates/goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json, the vectors every implementation of
// goat.push.seal.v1 (Rust, Swift, Kotlin) must reproduce byte for byte. This file derives them with node:crypto alone,
// so a mistake in one implementation cannot pass by agreeing with itself.
//
//   node scripts/sealed-push-vectors.ts          rewrite the fixture
//   node scripts/sealed-push-vectors.ts --check  fail when the committed fixture differs
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

const fixturePath = NodePath.resolve(
  fileURLToPath(new URL(".", import.meta.url)),
  "../crates/goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json",
);

const DOMAIN = "goat.push.seal.v1.";
const nul = Buffer.from([0]);
const sha256 = (...parts: ReadonlyArray<Buffer>): Buffer =>
  NodeCrypto.createHash("sha256").update(Buffer.concat(parts)).digest();
const hmac = (key: Buffer, data: Buffer): Buffer => NodeCrypto.createHmac("sha256", key).update(data).digest();
const label = (name: string): Buffer => Buffer.from(DOMAIN + name + "\0", "utf8");
const b64url = (bytes: Buffer): string => bytes.toString("base64url");

const be = (value: number, bytes: 4 | 8): Buffer => {
  const out = Buffer.alloc(bytes);
  if (bytes === 4) out.writeUInt32BE(value);
  else out.writeBigUInt64BE(BigInt(value));
  return out;
};

type Op = "alert" | "clear";

interface Input {
  readonly ikm: Buffer;
  readonly accountId: string;
  readonly deviceId: string;
  readonly keyEpoch: number;
  readonly seq: number;
  readonly op: Op;
  readonly structuralKey: string;
  readonly plaintext: string;
}

function seal(input: Input) {
  const { ikm, accountId, deviceId, keyEpoch, seq, op, structuralKey, plaintext } = input;
  const kid = b64url(sha256(label("kid"), ikm).subarray(0, 16));
  const salt = sha256(label("salt"), Buffer.from(accountId), nul, Buffer.from(deviceId));
  const prk = hmac(salt, ikm);
  // Both outputs fit one HKDF-Expand block: T(1) = HMAC(PRK, info || 0x01).
  const expand = (name: string): Buffer =>
    hmac(prk, Buffer.concat([label(name), be(keyEpoch, 4), be(seq, 8), Buffer.from([1])]));
  const cek = expand("cek");
  const nonce = expand("nonce").subarray(0, 12);
  const collapseToken = sha256(label("collapse"), ikm, nul, Buffer.from(structuralKey)).subarray(0, 16).toString("hex");
  const aad = Buffer.concat([
    label("aad"),
    Buffer.from([accountId, deviceId, String(keyEpoch), String(seq), op, collapseToken].join("\0")),
  ]);
  const cipher = NodeCrypto.createCipheriv("aes-256-gcm", cek, nonce);
  cipher.setAAD(aad);
  const sealed = Buffer.concat([cipher.update(plaintext, "utf8"), cipher.final(), cipher.getAuthTag()]);
  return {
    kid,
    saltHex: salt.toString("hex"),
    cekHex: cek.toString("hex"),
    nonceHex: nonce.toString("hex"),
    aadHex: aad.toString("hex"),
    collapseToken,
    ct: b64url(sealed),
  };
}

const ikm = Buffer.from(Array.from({ length: 32 }, (_, i) => i));
const base = { ikm, accountId: "acct_vector", deviceId: "paired-00112233", keyEpoch: 1 };

const alertKey = "env:env_1/thr:thr_abc/req:req_42";
const alertPayload = JSON.stringify({
  v: 1,
  op: "alert",
  eventId: "ev_01vector",
  kind: "needs_you",
  structuralKey: alertKey,
  environmentId: "env_1",
  threadId: "thr_abc",
  requestId: "req_42",
  title: "Build approval needed",
  subtitle: "mac-studio",
  body: "Run cargo test --workspace? 빌드할까요?",
  detail: "approval",
  bodyCut: true,
  badgeCount: 3,
  tsMs: 1797925200000,
  ttlSec: 3600,
});
const clearKey = "env:env_1/thr:thr_abc";
const clearPayload = JSON.stringify({
  v: 1,
  op: "clear",
  eventId: "ev_02vector",
  kind: "dismiss",
  structuralKey: clearKey,
  environmentId: "env_1",
  threadId: "thr_abc",
  badgeCount: 0,
  tsMs: 1797925260000,
  ttlSec: 3600,
});

function vector(name: string, extra: Omit<Input, "ikm" | "accountId" | "deviceId" | "keyEpoch">) {
  const input = { ...base, ...extra };
  return {
    name,
    ikmHex: ikm.toString("hex"),
    accountId: input.accountId,
    deviceId: input.deviceId,
    keyEpoch: input.keyEpoch,
    seq: input.seq,
    op: input.op,
    structuralKey: input.structuralKey,
    plaintext: input.plaintext,
    ...seal(input),
  };
}

const alert = vector("valid_alert_full_preview", { seq: 1, op: "alert", structuralKey: alertKey, plaintext: alertPayload });
const clear = vector("valid_clear_structural_key", { seq: 2, op: "clear", structuralKey: clearKey, plaintext: clearPayload });

function boundary(name: string, bytes: number, seq: number) {
  const { plaintext, ...rest } = vector(name, {
    seq,
    op: "alert",
    structuralKey: clearKey,
    plaintext: "a".repeat(bytes),
  });
  return { ...rest, plaintextBytes: Buffer.byteLength(plaintext) };
}

const flipLast = (ct: string): string => {
  const raw = Buffer.from(ct, "base64url");
  raw[raw.length - 1] = (raw[raw.length - 1] ?? 0) ^ 1;
  return b64url(raw);
};
const flipFirst = (ct: string): string => {
  const raw = Buffer.from(ct, "base64url");
  raw[0] = (raw[0] ?? 0) ^ 1;
  return b64url(raw);
};

/** Changes to the valid alert's envelope or address, each of which must fail to open and leave the ledger alone. */
const tampered = [
  { name: "tampered_aad_device_id", change: { deviceId: "paired-99999999" } },
  { name: "tampered_aad_account_id", change: { accountId: "acct_other" } },
  { name: "tampered_aad_seq", change: { seq: 7 } },
  { name: "tampered_aad_epoch", change: { keyEpoch: 2 } },
  { name: "tampered_aad_op", change: { op: "clear" } },
  { name: "tampered_collapse_token", change: { collapseToken: clear.collapseToken } },
  { name: "tampered_kid", change: { kid: "AAAAAAAAAAAAAAAAAAAAAA" } },
  { name: "tampered_ciphertext", change: { ct: flipFirst(alert.ct) } },
  { name: "tampered_gcm_tag", change: { ct: flipLast(alert.ct) } },
];

/** The bytes a host signs for a sealed notify; the relays (Rust and Go) and the host each rebuild them. */
function notify() {
  const envelopes = [alert, clear].map(v => ({
    deviceId: v.deviceId + "-" + v.op,
    v: 1,
    kid: v.kid,
    ep: v.keyEpoch,
    seq: v.seq,
    op: v.op,
    collapseToken: v.collapseToken,
    ct: v.ct,
  }));
  const digest = sha256(
    Buffer.from(envelopes.map(e => [e.deviceId, e.v, e.kid, e.ep, e.seq, e.op, e.collapseToken, e.ct].join("\0") + "\0").join("")),
  ).toString("hex");
  const sign = (badgeHint: number | null, withheldDeviceIds: ReadonlyArray<string>, hash: string) =>
    Buffer.from(
      ["pen-push/3 notify", "acct_vector", "ev_01vector", 3600, badgeHint ?? "", 1797925200000, withheldDeviceIds.join(","), hash].join("\0"),
    ).toString("hex");
  const withheldDeviceIds = ["old-1", "old-2"];
  return {
    accountId: "acct_vector",
    eventId: "ev_01vector",
    ttlSec: 3600,
    badgeHint: 2,
    tsMs: 1797925200000,
    withheldDeviceIds,
    sealedEnvelopes: envelopes,
    messageHex: sign(2, withheldDeviceIds, digest),
    emptyMessageHex: sign(null, [], sha256().toString("hex")),
  };
}

type Verdict = "accept" | "duplicate" | "too_old" | "invalid";

function trace(name: string, seqs: ReadonlyArray<number>) {
  let highest = 0;
  let bitmap = 0n;
  const steps = seqs.map(seq => {
    let verdict: Verdict = "accept";
    if (seq === 0) verdict = "invalid";
    else if (seq > highest) {
      const delta = seq - highest;
      bitmap = delta >= 128 ? 1n : ((bitmap << BigInt(delta)) | 1n) & ((1n << 128n) - 1n);
      highest = seq;
    } else {
      const offset = highest - seq;
      const bit = 1n << BigInt(offset);
      if (offset >= 128) verdict = "too_old";
      else if ((bitmap & bit) !== 0n) verdict = "duplicate";
      else bitmap |= bit;
    }
    return { seq, verdict, highestSeq: highest, windowBitmapHex: bitmap.toString(16).padStart(32, "0") };
  });
  return { name, steps };
}

const fixture = {
  scheme: "goat.push.seal.v1",
  maxPlaintextBytes: 2048,
  vectors: [alert, clear],
  // The plaintext is that many ASCII "a": 2048 bytes open, 2049 are refused before sealing and after opening.
  boundaries: [boundary("boundary_2048_bytes_ok", 2048, 3), boundary("boundary_2049_bytes_reject", 2049, 4)],
  tampered,
  notify: notify(),
  // Sequence 2 comes back while still in the window (offset 127), so it is a duplicate; sequence 3 of the second trace
  // was never seen at the same offset, so it is accepted.
  replayTraces: [
    trace("replay_window_128_matrix", [1, 2, 128, 129, 100, 100, 2, 1, 0]),
    trace("replay_window_edge", [1, 130, 3, 2, 3, 1_000_000, 130, 999_873, 999_872]),
  ],
};

const text = JSON.stringify(fixture, null, 2) + "\n";
if (process.argv.includes("--check")) {
  const committed = NodeFS.existsSync(fixturePath) ? NodeFS.readFileSync(fixturePath, "utf8") : "";
  if (committed !== text) {
    console.error("sealed-push-vectors: the fixture is out of date (node scripts/sealed-push-vectors.ts)");
    process.exit(1);
  }
  console.log("sealed-push-vectors: fixture is current");
} else {
  NodeFS.writeFileSync(fixturePath, text);
  console.log("sealed-push-vectors: wrote " + NodePath.relative(process.cwd(), fixturePath));
}

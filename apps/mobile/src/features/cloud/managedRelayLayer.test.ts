/// <reference types="node" />

import * as NodeCrypto from "node:crypto";

import { vi } from "vite-plus/test";
import { assert, describe, it } from "@effect/vitest";
import { ManagedRelay } from "@goat2/client-runtime/relay";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import { FetchHttpClient } from "effect/http";
import * as TestClock from "effect/testing/TestClock";

import * as Dpop from "./dpop";
import * as ManagedRelayLayer from "./managedRelayLayer";

vi.mock("expo-crypto", () => ({
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
  getRandomBytes: (byteCount: number) => new Uint8Array(NodeCrypto.randomBytes(byteCount)),
  getRandomBytesAsync: (byteCount: number) =>
    Promise.resolve(new Uint8Array(NodeCrypto.randomBytes(byteCount))),
  digest: (algorithm: string, data: Uint8Array) =>
    Promise.resolve(new Uint8Array(NodeCrypto.createHash(algorithm).update(data).digest()).buffer),
}));

// Every P-256 public key derivation: generating a proof key and validating a stored one each derive once.
let derives = 0;
vi.mock("@noble/curves/nist", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@noble/curves/nist")>();
  return {
    ...actual,
    p256: {
      ...actual.p256,
      getPublicKey: (...args: Parameters<typeof actual.p256.getPublicKey>) => {
        derives += 1;
        return actual.p256.getPublicKey(...args);
      },
    },
  };
});

const secureStore = new Map<string, string>();
// Reads and writes of the DPoP proof key. A missing key is also looked up under its legacy name, so one lookup reads
// once when the key is stored and twice when it is not. The access token store reads its own key from the same store.
let reads = 0;
let writes = 0;
let failReads = 0;
let heldRead: Promise<void> | undefined;
vi.mock("expo-secure-store", () => ({
  getItemAsync: async (key: string) => {
    if (!key.includes("dpop")) return secureStore.get(key) ?? null;
    reads += 1;
    if (heldRead) await heldRead;
    if (failReads > 0) {
      failReads -= 1;
      throw new Error("keychain locked");
    }
    return secureStore.get(key) ?? null;
  },
  setItemAsync: (key: string, value: string) => {
    if (key.includes("dpop")) writes += 1;
    secureStore.set(key, value);
    return Promise.resolve();
  },
  deleteItemAsync: (key: string) => {
    secureStore.delete(key);
    return Promise.resolve();
  },
}));

const RELAY_URL = "https://relay.example.test";
const PROOF_TARGET = { method: "POST", url: `${RELAY_URL}/v1/token` } as const;

const relayLayer = () =>
  ManagedRelayLayer.layer(RELAY_URL).pipe(
    Layer.provide(Layer.mergeAll(FetchHttpClient.layer, Dpop.layer)),
  );

function reset() {
  secureStore.clear();
  reads = 0;
  writes = 0;
  derives = 0;
  failReads = 0;
  heldRead = undefined;
}

function storedProofKeys() {
  return [...secureStore.entries()].filter(([key]) => key.includes("dpop"));
}

function holdProofKeyRead() {
  const gate = Promise.withResolvers<void>();
  heldRead = gate.promise;
  return () => {
    heldRead = undefined;
    gate.resolve();
  };
}

// Let runnable fibers settle, including any speculative lookup started by the layer.
const idle = TestClock.adjust("250 millis");

const waitFor = (check: () => void) =>
  Effect.promise(() => vi.waitFor(check, { timeout: 10_000, interval: 5 }));

function decodeSegment(segment: string): Record<string, unknown> {
  return JSON.parse(Buffer.from(segment, "base64url").toString("utf8")) as Record<string, unknown>;
}

// Checks the proof with Node's own crypto: an ES256 signature over its header and payload by the key in its header,
// and that key's RFC 7638 thumbprint is the one the signer reports.
function assertVerifiedProof(proof: string, thumbprint: string) {
  const [header, payload, signature] = proof.split(".");
  assert.isString(header);
  assert.isString(payload);
  assert.isString(signature);
  const decodedHeader = decodeSegment(header!);
  assert.equal(decodedHeader.typ, "dpop+jwt");
  assert.equal(decodedHeader.alg, "ES256");
  const jwk = decodedHeader.jwk as { kty: string; crv: string; x: string; y: string };
  const publicKey = NodeCrypto.createPublicKey({ key: jwk, format: "jwk" });
  assert.isTrue(
    NodeCrypto.verify(
      "sha256",
      Buffer.from(`${header}.${payload}`),
      { key: publicKey, dsaEncoding: "ieee-p1363" },
      Buffer.from(signature!, "base64url"),
    ),
  );
  const canonical = JSON.stringify({ crv: jwk.crv, kty: jwk.kty, x: jwk.x, y: jwk.y });
  assert.equal(NodeCrypto.createHash("sha256").update(canonical).digest("base64url"), thumbprint);
  const claims = decodeSegment(payload!);
  assert.equal(claims.htm, PROOF_TARGET.method);
  assert.equal(claims.htu, PROOF_TARGET.url);
}

// Creates a proof key through a first signer and returns what it stored.
const storeProofKey = Effect.gen(function* () {
  const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
  const thumbprint = yield* signer.thumbprint;
  const stored = storedProofKeys();
  assert.equal(stored.length, 1);
  return { thumbprint, stored: stored[0]! };
}).pipe(Effect.provide(relayLayer()));

describe("managed relay DPoP signer", () => {
  it.effect("builds the relay client and signer without reading, creating or validating the proof key", () =>
    Effect.gen(function* () {
      reset();
      yield* Effect.gen(function* () {
        yield* ManagedRelay.ManagedRelayClient;
        yield* ManagedRelay.ManagedRelayDpopSigner;
        yield* idle;
        assert.deepStrictEqual({ reads, writes, derives }, { reads: 0, writes: 0, derives: 0 });
      }).pipe(Effect.provide(relayLayer()));
      // Closing the layer starts nothing either.
      yield* idle;
      assert.deepStrictEqual({ reads, writes, derives }, { reads: 0, writes: 0, derives: 0 });
      assert.equal(storedProofKeys().length, 0);
    }),
  );

  it.effect("creates and stores a fresh proof key on first use, in one lookup shared by concurrent callers", () =>
    Effect.gen(function* () {
      reset();
      const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
      yield* idle;
      assert.equal(reads, 0);

      const release = holdProofKeyRead();
      let started = 0;
      const begin = Effect.sync(() => { started++; });
      const pending = yield* Effect.forkChild(Effect.all([
        Effect.andThen(begin, signer.thumbprint),
        Effect.andThen(begin, signer.createProof(PROOF_TARGET)),
        Effect.andThen(begin, signer.thumbprint),
      ], { concurrency: "unbounded" }));
      try {
        yield* waitFor(() => {
          assert.equal(started, 3);
          assert.equal(reads, 1);
        });
        assert.deepStrictEqual({ writes, derives }, { writes: 0, derives: 0 });
      } finally {
        release();
      }
      const [first, proof, second] = yield* Fiber.join(pending);
      // One lookup: the key and its legacy name were each read once, one key was generated and stored.
      assert.deepStrictEqual({ reads, writes, derives }, { reads: 2, writes: 1, derives: 1 });
      assert.equal(second, first);
      assert.equal(storedProofKeys().length, 1);
      assertVerifiedProof(proof, first);

      // Later uses reuse the cached key.
      assertVerifiedProof(yield* signer.createProof(PROOF_TARGET), first);
      assert.equal(yield* signer.thumbprint, first);
      assert.deepStrictEqual({ reads, writes, derives }, { reads: 2, writes: 1, derives: 1 });
    }).pipe(Effect.provide(relayLayer())),
  );

  it.effect("loads and validates a stored proof key on first use without rewriting it", () =>
    Effect.gen(function* () {
      reset();
      const created = yield* storeProofKey;
      reads = 0;
      writes = 0;
      derives = 0;

      yield* Effect.gen(function* () {
        const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
        yield* idle;
        assert.deepStrictEqual({ reads, writes, derives }, { reads: 0, writes: 0, derives: 0 });

        const [proof, thumbprint] = yield* Effect.all(
          [signer.createProof(PROOF_TARGET), signer.thumbprint],
          { concurrency: "unbounded" },
        );
        // One read of the stored key and one validation that its private key matches its public key.
        assert.deepStrictEqual({ reads, writes, derives }, { reads: 1, writes: 0, derives: 1 });
        assert.equal(thumbprint, created.thumbprint);
        assertVerifiedProof(proof, created.thumbprint);
        assert.deepStrictEqual(storedProofKeys(), [created.stored]);
      }).pipe(Effect.provide(relayLayer()));
    }),
  );

  it.effect("keeps no failed read: the next use reads the proof key again", () =>
    Effect.gen(function* () {
      reset();
      failReads = 1;
      const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
      const failed = yield* Effect.flip(signer.thumbprint);
      assert.equal(failed._tag, "ManagedRelayDpopKeyLoadError");
      assert.deepStrictEqual({ reads, writes }, { reads: 1, writes: 0 });

      const thumbprint = yield* signer.thumbprint;
      assert.equal(yield* signer.thumbprint, thumbprint);
      assert.deepStrictEqual({ reads, writes }, { reads: 3, writes: 1 });
    }).pipe(Effect.provide(relayLayer())),
  );

  it.effect("refuses an invalid stored proof key on every use and never overwrites it", () =>
    Effect.gen(function* () {
      reset();
      const created = yield* storeProofKey;
      const [key, value] = created.stored;
      const parsed = JSON.parse(value) as Record<string, string>;
      // A private key that does not match its stored public key.
      const tampered = JSON.stringify({ ...parsed, d: Buffer.from(NodeCrypto.randomBytes(32)).toString("base64url") });
      secureStore.set(key, tampered);
      reads = 0;
      writes = 0;
      derives = 0;

      yield* Effect.gen(function* () {
        const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
        const thumbprintError = yield* Effect.flip(signer.thumbprint);
        assert.equal(thumbprintError._tag, "ManagedRelayDpopKeyLoadError");
        const proofError = yield* Effect.flip(signer.createProof(PROOF_TARGET));
        assert.equal(proofError._tag, "ManagedRelayDpopProofCreationError");
        // Each use read and checked the key again; none replaced it.
        assert.deepStrictEqual({ reads, writes, derives }, { reads: 2, writes: 0, derives: 2 });
        assert.deepStrictEqual(storedProofKeys(), [[key, tampered]]);
      }).pipe(Effect.provide(relayLayer()));
    }),
  );

  it.effect("drops the lookup of an interrupted first use, so the next use loads the key again", () =>
    Effect.gen(function* () {
      reset();
      const created = yield* storeProofKey;
      reads = 0;
      writes = 0;
      derives = 0;
      const release = holdProofKeyRead();

      yield* Effect.gen(function* () {
        const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
        const pending = yield* Effect.forkChild(signer.thumbprint);
        yield* waitFor(() => assert.equal(reads, 1));
        yield* Fiber.interrupt(pending);
        release();
        yield* idle;

        assert.equal(yield* signer.thumbprint, created.thumbprint);
        assert.deepStrictEqual({ reads, writes }, { reads: 2, writes: 0 });
        assert.deepStrictEqual(storedProofKeys(), [created.stored]);
      }).pipe(Effect.provide(relayLayer()));
    }),
  );
});

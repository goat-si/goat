/// <reference types="node" />

import * as NodeCrypto from "node:crypto";

import { vi } from "vite-plus/test";
import { assert, describe, it } from "@effect/vitest";
import { ManagedRelay } from "@goat2/client-runtime/relay";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { FetchHttpClient } from "effect/http";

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

const secureStore = new Map<string, string>();
// Reads of the DPoP proof key (a missing key is also looked up under its legacy name); the access token store reads
// its own key from the same store.
let reads = 0;
let failReads = 0;
vi.mock("expo-secure-store", () => ({
  getItemAsync: (key: string) => {
    if (!key.includes("dpop")) return Promise.resolve(secureStore.get(key) ?? null);
    reads += 1;
    if (failReads > 0) {
      failReads -= 1;
      return Promise.reject(new Error("keychain locked"));
    }
    return Promise.resolve(secureStore.get(key) ?? null);
  },
  setItemAsync: (key: string, value: string) => {
    secureStore.set(key, value);
    return Promise.resolve();
  },
  deleteItemAsync: (key: string) => {
    secureStore.delete(key);
    return Promise.resolve();
  },
}));

describe("managed relay DPoP signer", () => {
  const signerLayer = () =>
    ManagedRelayLayer.layer("https://relay.example.test").pipe(
      Layer.provide(Layer.mergeAll(FetchHttpClient.layer, Dpop.layer)),
    );

  it.effect("creates the proof key in the background once the layer is built", () => {
    secureStore.clear();
    reads = 0;
    failReads = 0;
    return Effect.gen(function* () {
      const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
      // No request has asked for the key yet; the warm-up alone reads, generates and stores it.
      yield* Effect.promise(() =>
        vi.waitFor(() => assert.equal([...secureStore.keys()].filter((key) => key.includes("dpop")).length, 1), {
          timeout: 10_000,
          interval: 10,
        }),
      );
      const warmReads = reads;
      assert.isAbove(warmReads, 0);

      // The first use reuses the warmed key instead of loading it again.
      const thumbprint = yield* signer.thumbprint;
      assert.equal(yield* signer.thumbprint, thumbprint);
      assert.equal(reads, warmReads);
    }).pipe(Effect.provide(signerLayer()));
  });

  it.effect("keeps no failed load: the next use reads the proof key again", () => {
    failReads = Number.POSITIVE_INFINITY;
    return Effect.gen(function* () {
      const signer = yield* ManagedRelay.ManagedRelayDpopSigner;
      // The warm-up and this call both fail while the keychain is locked.
      const failed = yield* Effect.flip(signer.thumbprint);
      assert.equal(failed._tag, "ManagedRelayDpopKeyLoadError");

      failReads = 0;
      const thumbprint = yield* signer.thumbprint;
      assert.equal(yield* signer.thumbprint, thumbprint);
    }).pipe(Effect.provide(signerLayer()));
  });
});

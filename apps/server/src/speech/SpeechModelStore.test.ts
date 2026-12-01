// @effect-diagnostics nodeBuiltinImport:off - test fixture digest.
import * as NodeCrypto from "node:crypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Stream from "effect/Stream";
import { HttpClient, HttpClientError, HttpClientRequest, HttpClientResponse } from "effect/http";

import * as HostProcess from "@goat/shared/HostProcess";

import * as ServerConfig from "../config.ts";
import { getSpeechModel, type SpeechModel } from "./model.ts";
import * as SpeechModelStore from "./SpeechModelStore.ts";

const bytes = Uint8Array.from({ length: 64 }, (_, index) => (index * 7) % 256);
const SPLIT = 20;

const harness = Effect.gen(function* () {
  const model: SpeechModel = {
    ...getSpeechModel("handy-computer/whisper-tiny-gguf")!,
    filename: "model.gguf",
    size: bytes.length,
    sha256: NodeCrypto.createHash("sha256").update(bytes).digest("hex"),
  };
  const config = yield* ServerConfig.ServerConfig;
  const path = yield* Path.Path;
  const fs = yield* FileSystem.FileSystem;
  const directory = path.join(config.stateDir, "speech", "models");
  const stale = path.join(directory, model.filename);
  yield* fs.makeDirectory(directory, { recursive: true });
  yield* fs.writeFile(stale, new Uint8Array(bytes.length));
  const requests: HttpClientRequest.HttpClientRequest[] = [];
  const transportFailure = (request: HttpClientRequest.HttpClientRequest) =>
    new HttpClientError.HttpClientError({
      reason: new HttpClientError.TransportError({ request, cause: new Error("reset") }),
    });
  const bodies = {
    current: (
      request: HttpClientRequest.HttpClientRequest,
    ): Stream.Stream<Uint8Array, HttpClientError.HttpClientError> =>
      Stream.fail(transportFailure(request)),
  };
  const client = HttpClient.make((request) =>
    Effect.sync(() => {
      requests.push(request);
      const body = bodies.current(request);
      const from = Number(/^bytes=(\d+)-$/.exec(request.headers["range"] ?? "")?.[1] ?? 0);
      const resumed = from > 0;
      return Object.defineProperty(
        HttpClientResponse.fromWeb(
          request,
          new Response(null, {
            status: resumed ? 206 : 200,
            headers: resumed
              ? {
                  "content-range": `bytes ${from}-${bytes.length - 1}/${bytes.length}`,
                  "content-length": String(bytes.length - from),
                }
              : { "content-length": String(bytes.length) },
          }),
        ),
        "stream",
        { value: body },
      );
    }),
  );
  const openStore = SpeechModelStore.SpeechModelStore.pipe(
    Effect.provide(
      SpeechModelStore.layer.pipe(Layer.provide(Layer.succeed(HttpClient.HttpClient, client))),
    ),
  );
  const store = yield* openStore;
  return {
    model,
    directory,
    stale,
    fs,
    requests,
    bodies,
    transportFailure,
    store,
    openStore,
  };
});

const dependencies = ServerConfig.layerTest("/tmp", { prefix: "speech-model-store-" }).pipe(
  Layer.provideMerge(NodeServices.layer),
);

it.effect("resumes an interrupted transfer, replaces a corrupt same-size file, and marks it", () =>
  Effect.gen(function* () {
    const h = yield* harness;
    h.bodies.current = (request) =>
      request.headers["range"]
        ? Stream.succeed(bytes.subarray(SPLIT))
        : Stream.concat(
            Stream.succeed(bytes.subarray(0, SPLIT)),
            Stream.fail(h.transportFailure(request)),
          );
    expect(yield* h.store.isReady(h.model)).toBe(true);
    expect(yield* h.store.installedPath(h.model)).toBeUndefined();
    expect(yield* h.store.isReady(h.model)).toBe(false);

    const progress: number[] = [];
    const installed = yield* h.store.download(h.model, {
      onProgress: (downloaded) => progress.push(downloaded),
    });
    expect(installed).toBe(h.stale);
    expect(h.requests.map((request) => request.headers["range"])).toEqual([
      undefined,
      `bytes=${SPLIT}-`,
    ]);
    expect(h.requests.map((request) => request.url)).toEqual([
      "https://huggingface.co/handy-computer/whisper-tiny-gguf/resolve/6687f30c99641ee265df421e582354adbc8848fc/model.gguf",
      "https://huggingface.co/handy-computer/whisper-tiny-gguf/resolve/6687f30c99641ee265df421e582354adbc8848fc/model.gguf",
    ]);
    expect(progress.at(0)).toBe(0);
    expect(progress.at(-1)).toBe(bytes.length);
    expect([...(yield* h.fs.readFile(installed))]).toEqual([...bytes]);
    expect((yield* h.fs.readDirectory(h.directory)).sort()).toEqual([
      "model.gguf",
      "model.gguf.verified",
    ]);
    expect(yield* h.store.isReady(h.model)).toBe(true);
    expect(yield* h.store.installedPath(h.model)).toBe(installed);
  }).pipe(Effect.provide(dependencies)),
);

it.effect("rejects a same-size download whose SHA-256 differs from the catalog", () =>
  Effect.gen(function* () {
    const h = yield* harness;
    h.bodies.current = () => Stream.succeed(new Uint8Array(bytes.length));
    const result = yield* Effect.result(h.store.download(h.model));
    expect(result).toMatchObject({ _tag: "Failure", failure: { reason: "verification" } });
    expect(yield* h.fs.readDirectory(h.directory)).toEqual(["model.gguf"]);
    expect(yield* h.store.installedPath(h.model)).toBeUndefined();
  }).pipe(Effect.provide(dependencies)),
);

it.effect("rejects a download that exceeds its catalog size", () =>
  Effect.gen(function* () {
    const h = yield* harness;
    h.bodies.current = () => Stream.succeed(new Uint8Array(bytes.length + 1));
    const result = yield* Effect.result(h.store.download(h.model));
    expect(result).toMatchObject({ _tag: "Failure", failure: { reason: "size" } });
    expect(yield* h.fs.readDirectory(h.directory)).toEqual(["model.gguf"]);
  }).pipe(Effect.provide(dependencies)),
);

it.effect("resumes bytes a failed download already received on the next download", () =>
  Effect.gen(function* () {
    const h = yield* harness;
    h.bodies.current = (request) =>
      request.headers["range"]
        ? Stream.fail(h.transportFailure(request))
        : Stream.concat(
            Stream.succeed(bytes.subarray(0, SPLIT)),
            Stream.fail(h.transportFailure(request)),
          );
    const failed = yield* Effect.result(h.store.download(h.model));
    expect(failed._tag).toBe("Failure");

    h.bodies.current = (request) =>
      Stream.succeed(request.headers["range"] ? bytes.subarray(SPLIT) : bytes);
    const firstRetry = h.requests.length;
    const installed = yield* h.store.download(h.model);
    expect([...(yield* h.fs.readFile(installed))]).toEqual([...bytes]);
    expect(h.requests[firstRetry]?.headers["range"]).toBe(`bytes=${SPLIT}-`);
  }).pipe(Effect.provide(dependencies)),
);

it.effect("keeps a cancelled download's bytes across a restart and resumes from them", () =>
  Effect.gen(function* () {
    const h = yield* harness;
    const written = yield* Deferred.make<void>();
    h.bodies.current = () =>
      Stream.succeed(bytes.subarray(0, SPLIT)).pipe(
        Stream.concat(Stream.fromEffect(Deferred.succeed(written, undefined)).pipe(Stream.drain)),
        Stream.concat(Stream.never),
      );
    const fiber = yield* h.store.download(h.model).pipe(Effect.forkChild);
    yield* Deferred.await(written);
    yield* Fiber.interrupt(fiber);
    expect([...(yield* h.fs.readFile(h.stale))]).toEqual([...new Uint8Array(bytes.length)]);
    const store = yield* h.openStore;
    expect((yield* h.fs.readDirectory(h.directory)).sort()).toEqual([
      "model.gguf",
      "model.gguf.part",
    ]);

    h.bodies.current = (request) =>
      Stream.succeed(request.headers["range"] ? bytes.subarray(SPLIT) : bytes);
    const resumedFrom = h.requests.length;
    expect([...(yield* h.fs.readFile(yield* store.download(h.model)))]).toEqual([...bytes]);
    expect(h.requests[resumedFrom]?.headers["range"]).toBe(`bytes=${SPLIT}-`);
  }).pipe(Effect.provide(dependencies)),
);

it.effect("keeps retrying while each dropped connection still delivers bytes", () =>
  Effect.gen(function* () {
    const h = yield* harness;
    h.bodies.current = (request) => {
      const from = Number(/^bytes=(\d+)-$/.exec(request.headers["range"] ?? "")?.[1] ?? 0);
      return Stream.concat(
        Stream.succeed(bytes.subarray(from, from + 8)),
        from + 8 >= bytes.length ? Stream.empty : Stream.fail(h.transportFailure(request)),
      );
    };
    expect([...(yield* h.fs.readFile(yield* h.store.download(h.model)))]).toEqual([...bytes]);
    expect(h.requests).toHaveLength(bytes.length / 8);
  }).pipe(Effect.provide(dependencies)),
);

it.effect("links a verified model file from another folder and never deletes it", () =>
  Effect.gen(function* () {
    const h = yield* harness;
    const path = yield* Path.Path;
    const elsewhere = yield* h.fs.makeTempDirectoryScoped({ prefix: "speech-other-app-" });
    const nested = path.join(elsewhere, "hub", "snapshots");
    yield* h.fs.makeDirectory(nested, { recursive: true });
    const impostor = path.join(elsewhere, "same-size.gguf");
    const existing = path.join(nested, "renamed-by-the-other-app.gguf");
    yield* h.fs.writeFile(impostor, new Uint8Array(bytes.length));
    yield* h.fs.writeFile(existing, bytes);

    expect(yield* h.store.link([h.model], impostor)).toEqual([]);
    expect(yield* h.store.linkedFrom(h.model)).toBeUndefined();

    expect(yield* h.store.link([h.model], elsewhere)).toEqual([h.model.id]);
    expect(yield* h.store.linkedFrom(h.model)).toBe(existing);
    expect(yield* h.store.installedPath(h.model)).toBe(h.stale);
    expect(h.requests).toHaveLength(0);
    // Pointing at GOAT's own folder must not turn the link into a link to itself.
    expect(yield* h.store.link([h.model], h.directory)).toEqual([]);
    expect(yield* h.store.installedPath(h.model)).toBe(h.stale);

    yield* h.store.remove(h.model);
    expect(yield* h.store.isReady(h.model)).toBe(false);
    expect([...(yield* h.fs.readFile(existing))]).toEqual([...bytes]);
  }).pipe(Effect.scoped, Effect.provide(dependencies)),
);

it.effect("installs from a Hugging Face cache copy instead of downloading", () =>
  Effect.gen(function* () {
    const h = yield* harness;
    const path = yield* Path.Path;
    const home = yield* h.fs.makeTempDirectoryScoped({ prefix: "speech-home-" });
    const snapshot = path.join(
      home,
      `.cache/huggingface/hub/models--${h.model.id.replace("/", "--")}/snapshots`,
      h.model.revision,
    );
    yield* h.fs.makeDirectory(snapshot, { recursive: true });
    const cached = path.join(snapshot, h.model.filename);
    yield* h.fs.writeFile(cached, bytes);
    const store = yield* h.openStore.pipe(Effect.provideService(HostProcess.HomeDirectory, home));

    expect(yield* store.download(h.model)).toBe(h.stale);
    expect(yield* store.linkedFrom(h.model)).toBe(cached);
    expect(h.requests).toHaveLength(0);
  }).pipe(Effect.scoped, Effect.provide(dependencies)),
);

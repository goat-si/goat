import { afterEach, expect, it, vi } from "vitest";
import { Group, Mesh, MeshBasicMaterial, PlaneGeometry } from "three";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";
import { loadDeviceModel, preloadDeviceModel } from "./modelScene.ts";

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("aborts the underlying model request when its last waiter leaves", async () => {
  let fetchSignal: AbortSignal | undefined;
  vi.stubGlobal("fetch", vi.fn((_url: string, init: RequestInit) => {
    fetchSignal = init.signal as AbortSignal;
    return new Promise((_resolve, reject) => {
      fetchSignal!.addEventListener("abort", () => reject(fetchSignal!.reason));
    });
  }));
  const controller = new AbortController();
  const result = loadDeviceModel({ id: "ipad-pro-13-m5", url: "/abort-model-test.glb" }, controller.signal);
  controller.abort();
  await expect(result).rejects.toMatchObject({ name: "AbortError" });
  expect(fetchSignal?.aborted).toBe(true);
});

it("disposes a scene when cancellation happens while parsing", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(new Uint8Array([1]))));
  vi.stubGlobal("location", { href: "http://localhost/" });
  const geometry = new PlaneGeometry();
  const material = new MeshBasicMaterial();
  const disposeGeometry = vi.spyOn(geometry, "dispose");
  const disposeMaterial = vi.spyOn(material, "dispose");
  const scene = new Group();
  scene.add(new Mesh(geometry, material));
  const controller = new AbortController();
  vi.spyOn(GLTFLoader.prototype, "parseAsync").mockImplementation(async () => {
    controller.abort();
    return { scene } as Awaited<ReturnType<GLTFLoader["parseAsync"]>>;
  });
  await expect(loadDeviceModel({ id: "ipad-pro-13-m5", url: "/parse-cancel-test.glb" }, controller.signal))
    .rejects.toMatchObject({ name: "AbortError" });
  expect(disposeGeometry).toHaveBeenCalledOnce();
  expect(disposeMaterial).toHaveBeenCalledOnce();
});

it("keeps a shared fetch alive until the final waiter aborts", async () => {
  let fetchSignal: AbortSignal | undefined;
  const fetchMock = vi.fn((_url: string, init: RequestInit) => {
    fetchSignal = init.signal as AbortSignal;
    return new Promise((_resolve, reject) => {
      fetchSignal!.addEventListener("abort", () => reject(fetchSignal!.reason));
    });
  });
  vi.stubGlobal("fetch", fetchMock);
  const a = new AbortController();
  const b = new AbortController();
  const source = { id: "ipad-pro-13-m5" as const, url: "/shared-model-test.glb" };
  const first = loadDeviceModel(source, a.signal);
  const second = loadDeviceModel(source, b.signal);
  a.abort();
  await expect(first).rejects.toMatchObject({ name: "AbortError" });
  expect(fetchMock).toHaveBeenCalledTimes(1);
  expect(fetchSignal?.aborted).toBe(false);
  b.abort();
  await expect(second).rejects.toMatchObject({ name: "AbortError" });
  expect(fetchSignal?.aborted).toBe(true);
});

it("allows viewer cancellation to abort a request started by preloadDeviceModel", async () => {
  let fetchSignal: AbortSignal | undefined;
  vi.stubGlobal("fetch", vi.fn((_url: string, init: RequestInit) => {
    fetchSignal = init.signal as AbortSignal;
    return new Promise((_resolve, reject) => {
      fetchSignal!.addEventListener("abort", () => reject(fetchSignal!.reason));
    });
  }));
  const source = { id: "ipad-pro-13-m5" as const, url: "/preload-abort-test.glb" };
  preloadDeviceModel(source);
  const controller = new AbortController();
  const load = loadDeviceModel(source, controller.signal);
  controller.abort();
  await expect(load).rejects.toMatchObject({ name: "AbortError" });
  expect(fetchSignal?.aborted).toBe(true);
});

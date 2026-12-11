// The web adaptation's tests (moved from the deleted apps/web/src/v1/packages/client-runtime copy, devlog
// 2026-12-08-v1-packages-mirror-cleanup-phase3); GOAT 1's own cases stay in the sibling .test.ts file.
import { afterEach, expect, it, vi } from "vite-plus/test";
import { Group, Mesh, MeshBasicMaterial, PlaneGeometry } from "three";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";
import { clearDeviceModelCache, getDeviceModelCacheSize, loadDeviceModel, preloadDeviceModel } from "./modelScene.ts";
import { createRenderScheduler } from "./renderScheduler.ts";

afterEach(() => { clearDeviceModelCache(); vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("pauses pending rendering while hidden and coalesces changes until visible", () => {
  const doc = new EventTarget() as EventTarget & { hidden: boolean };
  doc.hidden = false;
  vi.stubGlobal("document", doc);
  const callbacks = new Map<number, FrameRequestCallback>();
  let id = 0;
  const render = vi.fn();
  const scheduler = createRenderScheduler(render, (cb) => { callbacks.set(++id, cb); return id; }, (key) => { callbacks.delete(key); });
  scheduler.invalidate();
  doc.hidden = true;
  doc.dispatchEvent(new Event("visibilitychange"));
  expect(callbacks.size).toBe(0);
  scheduler.invalidate();
  scheduler.invalidate();
  doc.hidden = false;
  doc.dispatchEvent(new Event("visibilitychange"));
  expect(callbacks.size).toBe(1);
  callbacks.values().next().value!(0);
  expect(render).toHaveBeenCalledOnce();
  scheduler.dispose();
  doc.dispatchEvent(new Event("visibilitychange"));
  expect(render).toHaveBeenCalledOnce();
});

it("evicts least recently used model bytes and clears idle timers", async () => {
  vi.useFakeTimers();
  const fetchMock = vi.fn(async () => new Response(new Uint8Array([1])));
  vi.stubGlobal("fetch", fetchMock);
  vi.stubGlobal("location", { href: "http://localhost/" });
  vi.spyOn(GLTFLoader.prototype, "parseAsync").mockResolvedValue({ scene: new Group() } as Awaited<ReturnType<GLTFLoader["parseAsync"]>>);
  const load = (url: string) => loadDeviceModel({ id: "ipad-pro-13-m5", url }, new AbortController().signal);
  await load("/lru-a.glb"); await load("/lru-b.glb"); await load("/lru-a.glb"); await load("/lru-c.glb");
  expect(getDeviceModelCacheSize()).toBe(2);
  await load("/lru-b.glb");
  expect(fetchMock).toHaveBeenCalledTimes(4);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(getDeviceModelCacheSize()).toBe(0);
  expect(vi.getTimerCount()).toBe(0);
  await load("/lru-d.glb");
  clearDeviceModelCache();
  expect(vi.getTimerCount()).toBe(0);
});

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

// @effect-diagnostics globalFetch:off - This browser-only renderer owns abortable asset requests without an Effect runtime, like the live stream.
import { Box3, Group, Mesh, MeshBasicMaterial, Texture, type Material, type Object3D } from "three";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";
import type { DeviceAssetSource } from "./model.ts";
import { createDisplayProjection, createDisplayScreenRect, updateDisplayUv, type PhoneDisplayLayout } from "./phoneScene.ts";

type ModelRequest = { promise: Promise<ArrayBuffer>; controller: AbortController; waiters: number; settled: boolean };
const inFlightModels = new Map<string, ModelRequest>();
const settledModels = new Map<string, { bytes: ArrayBuffer; timer: ReturnType<typeof setTimeout> }>();
const MODEL_CACHE_TTL_MS = 60_000;
const MAX_CACHED_MODELS = 2;

function removeSettled(url: string) {
  const entry = settledModels.get(url);
  if (entry) clearTimeout(entry.timer);
  settledModels.delete(url);
}
function cacheModel(url: string, bytes: ArrayBuffer) {
  removeSettled(url);
  const timer = setTimeout(() => removeSettled(url), MODEL_CACHE_TTL_MS);
  (timer as unknown as { unref?: () => void }).unref?.();
  settledModels.set(url, { bytes, timer });
  while (settledModels.size > MAX_CACHED_MODELS) removeSettled(settledModels.keys().next().value!);
}
export function clearDeviceModelCache() {
  for (const url of settledModels.keys()) removeSettled(url);
}
export function getDeviceModelCacheSize() { return settledModels.size; }
function getModelBytes(url: string, signal?: AbortSignal, passive = false): Promise<ArrayBuffer> {
  signal?.throwIfAborted();
  const cached = settledModels.get(url);
  if (cached) {
    cacheModel(url, cached.bytes);
    return Promise.resolve(cached.bytes);
  }
  let entry = inFlightModels.get(url);
  if (!entry) {
  const controller = new AbortController();
  const request: ModelRequest = { controller, waiters: 0, settled: false, promise: Promise.resolve(new ArrayBuffer(0)) };
  request.promise = fetch(url, { signal: controller.signal }).then((response) => {
    if (!response.ok) throw new Error(`Device model request failed: ${response.status}`);
    return response.arrayBuffer();
  }).then((bytes) => {
    if (inFlightModels.get(url) === request) cacheModel(url, bytes);
    return bytes;
  }).catch((cause: unknown) => {
    if (inFlightModels.get(url) === request) inFlightModels.delete(url);
    throw cause;
  }).finally(() => {
    request.settled = true;
    if (inFlightModels.get(url) === request) inFlightModels.delete(url);
  });
  inFlightModels.set(url, request);
  entry = request;
  }
  const current = entry;
  if (passive) return current.promise;
  current.waiters++;
  return new Promise((resolve, reject) => {
    let finished = false;
    const finish = () => {
      if (finished) return false;
      finished = true;
      signal?.removeEventListener("abort", onAbort);
      current.waiters--;
      return true;
    };
    const onAbort = () => {
      if (!finish()) return;
      if (!current.settled && current.waiters === 0) {
        if (inFlightModels.get(url) === current) inFlightModels.delete(url);
        current.controller.abort();
      }
      reject(signal?.reason ?? new DOMException("Aborted", "AbortError"));
    };
    signal?.addEventListener("abort", onAbort, { once: true });
    current.promise.then((buffer) => { if (finish()) resolve(buffer); }, (cause: unknown) => { if (finish()) reject(cause); });
  });
}

export function preloadDeviceModel(source: DeviceAssetSource | null): void {
  if (source) void getModelBytes(source.url, undefined, true).catch(() => {});
}

/** GLB resources belong to one viewer; the live framebuffer texture belongs to its stream presentation. */
export function disposeDeviceModel(root: Object3D) {
  const geometries = new Set<Mesh["geometry"]>();
  const materials = new Set<Material>();
  const textures = new Set<Texture>();
  root.traverse((object) => {
    if (!(object instanceof Mesh)) return;
    geometries.add(object.geometry);
    for (const material of Array.isArray(object.material) ? object.material : [object.material]) {
      materials.add(material);
      for (const value of Object.values(material)) {
        if (value instanceof Texture) textures.add(value);
      }
    }
  });
  for (const geometry of geometries) geometry.dispose();
  for (const material of materials) material.dispose();
  const images = new Set<ImageBitmap>();
  for (const texture of textures) {
    texture.dispose();
    if (typeof ImageBitmap !== "undefined" && texture.image instanceof ImageBitmap)
      images.add(texture.image);
  }
  for (const image of images) image.close();
}

export function createImportedPhoneScene(
  asset: Group,
  texture: Texture,
  initial: PhoneDisplayLayout,
) {
  const screens: Mesh[] = [];
  asset.traverse((object) => {
    if (object instanceof Mesh && object.name === "device-screen") screens.push(object);
  });
  const display = screens[0];
  if (!display || screens.length !== 1)
    throw new Error("Device model must have one device-screen mesh");
  asset.updateMatrixWorld(true);
  const screenBounds = new Box3().setFromObject(display);
  const screenWidth = screenBounds.max.x - screenBounds.min.x;
  const screenHeight = screenBounds.max.y - screenBounds.min.y;
  if (
    display.matrixWorld.elements.some(
      (value, index) =>
        !Number.isFinite(value) || Math.abs(value - (index % 5 === 0 ? 1 : 0)) > 0.001,
    ) ||
    !Number.isFinite(screenWidth) ||
    !Number.isFinite(screenHeight) ||
    !Number.isFinite(screenBounds.min.z) ||
    !Number.isFinite(screenBounds.max.z) ||
    screenWidth <= 0 ||
    Math.abs(screenHeight - 2.2) > 0.001 ||
    Math.abs(screenBounds.min.x + screenBounds.max.x) > 0.001 ||
    Math.abs(screenBounds.min.y + screenBounds.max.y) > 0.001 ||
    screenBounds.max.z - screenBounds.min.z > 0.001
  )
    throw new Error("Device model display is not normalized");
  updateDisplayUv(display.geometry, screenWidth, screenHeight, initial);
  const originalMaterial = display.material;
  const screenMaterial = new MeshBasicMaterial({ map: texture, toneMapped: false });
  display.material = screenMaterial;
  const root = new Group();
  const orientation = new Group();
  orientation.add(asset);
  root.add(orientation);
  const bounds = new Box3().setFromObject(asset);
  let layout = initial;
  const projection = createDisplayProjection(
    display,
    orientation,
    screenWidth,
    screenHeight,
    () => layout,
  );
  const screenRect = createDisplayScreenRect(display, orientation, screenWidth, screenHeight);
  return {
    root,
    orientation,
    width: bounds.max.x - bounds.min.x,
    height: bounds.max.y - bounds.min.y,
    setDisplay(nextTexture: Texture, nextLayout: PhoneDisplayLayout) {
      layout = nextLayout;
      screenMaterial.map = nextTexture;
      updateDisplayUv(display.geometry, screenWidth, screenHeight, layout);
    },
    screenPoint: projection,
    screenRect,
    dispose() {
      // The model slot owns imported resources. This scene owns only its replacement screen material.
      display.material = originalMaterial;
      screenMaterial.map = null;
      screenMaterial.dispose();
      orientation.remove(asset);
    },
  };
}

export async function loadDeviceModel(source: DeviceAssetSource, signal: AbortSignal) {
  signal.throwIfAborted();
  const cached = await getModelBytes(source.url, signal);
  signal.throwIfAborted();
  const data = cached.slice(0);
  const gltf = await new GLTFLoader().parseAsync(
    data,
    new URL(".", new URL(source.url, globalThis.location.href)).href,
  );
  if (signal.aborted) {
    disposeDeviceModel(gltf.scene);
    signal.throwIfAborted();
  }
  return { asset: gltf.scene, dispose: () => disposeDeviceModel(gltf.scene) };
}

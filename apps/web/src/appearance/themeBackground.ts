// Paints a theme's background image. The bytes stay out of the theme: a host that keeps them answers with its own URL, and
// for an older host they are in this device's IndexedDB. Loaded only once a theme has an image.
import "./themeBackground.css";
import type { ImportedThemePalette } from "../appearanceThemeImport.ts";
import { DEVICE_SCHEME } from "./themeDeviceExtras.ts";
import { hostHttpBase } from "../host/hostHttpBase.ts";
import { fetchHostedAssetBlobUrl, isHostedWeb } from "../hosted/hostedHttp.ts";

const HOST_URL = /^\/api\/appearance\/themes\/[A-Za-z0-9_-]{1,128}\/background\?v=[\w.%~-]+$/;
const DATABASE = "goat2-theme-backgrounds";
const STORE = "images";
export const DEFAULT_BACKGROUND_OPACITY = 0.3;

function withStore<T>(mode: IDBTransactionMode, work: (store: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    const opening = indexedDB.open(DATABASE, 1);
    opening.onupgradeneeded = () => opening.result.createObjectStore(STORE);
    opening.onerror = () => reject(opening.error ?? new Error("IndexedDB is not available"));
    opening.onsuccess = () => {
      const database = opening.result;
      const transaction = database.transaction(STORE, mode);
      const request = work(transaction.objectStore(STORE));
      transaction.oncomplete = () => {
        database.close();
        resolve(request.result);
      };
      transaction.onabort = () => {
        database.close();
        reject(transaction.error ?? new Error("The image was not stored"));
      };
    };
  });
}

/** Keeps an image on this device for a theme and returns the URL its record carries. */
export async function storeDeviceBackground(themeId: string, image: Blob): Promise<string> {
  await withStore("readwrite", (store) => store.put(image, themeId));
  // A new address each time, so a replaced image is drawn again.
  return `${DEVICE_SCHEME}${themeId}#${Date.now()}`;
}

/** The image kept on this device for a theme, or null. */
export async function readDeviceBackground(themeId: string): Promise<Blob | null> {
  const image = await withStore<unknown>("readonly", (store) => store.get(themeId));
  return image instanceof Blob ? image : null;
}

export async function deleteDeviceBackground(themeId: string): Promise<void> {
  await withStore("readwrite", (store) => store.delete(themeId));
}

let current = "";
let revision = 0;
let objectUrl: string | null = null;

async function displayUrl(url: string): Promise<string | null> {
  if (url.startsWith("blob:")) return url;
  if (url.startsWith(DEVICE_SCHEME)) {
    const image = await readDeviceBackground(url.slice(DEVICE_SCHEME.length).split("#")[0] ?? "");
    return image ? URL.createObjectURL(image) : null;
  }
  if (!HOST_URL.test(url)) return null;
  if (isHostedWeb()) return fetchHostedAssetBlobUrl(url);
  const base = hostHttpBase();
  return base === null ? null : base + url;
}

/** Shows the theme's image, or none. The last call wins, and an image that does not load leaves the plain canvas. */
export async function applyThemeBackground(theme: ImportedThemePalette | null): Promise<void> {
  const root = document.documentElement;
  const image = theme?.backgroundImage;
  const url = typeof image?.["url"] === "string" ? image["url"] : "";
  const opacity = typeof image?.["opacity"] === "number" ? image["opacity"] : DEFAULT_BACKGROUND_OPACITY;
  if (url) root.style.setProperty("--theme-background-opacity", String(Math.min(1, Math.max(0, opacity))));
  if (url === current) return;
  current = url;
  const mine = ++revision;
  const shown = url ? await displayUrl(url).catch(() => null) : null;
  if (mine !== revision) {
    if (shown?.startsWith("blob:") && url.startsWith(DEVICE_SCHEME)) URL.revokeObjectURL(shown);
    return;
  }
  // An image that did not load is asked for again the next time the theme is painted.
  if (url && !shown) current = "";
  if (objectUrl) URL.revokeObjectURL(objectUrl);
  objectUrl = shown && url.startsWith(DEVICE_SCHEME) ? shown : null;
  if (shown) {
    root.style.setProperty("--theme-background-image", `url(${JSON.stringify(shown)})`);
    root.setAttribute("data-theme-background", "");
  } else {
    root.style.removeProperty("--theme-background-image");
    root.style.removeProperty("--theme-background-opacity");
    root.removeAttribute("data-theme-background");
  }
}

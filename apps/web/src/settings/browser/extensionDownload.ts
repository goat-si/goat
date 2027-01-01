// Gets the browser extension as a file: unpacked in the Downloads folder of the chosen machine, or as a ZIP for this browser.
import { isLoopbackHost } from "../../fleet/fleetRuntimeClient.ts";
import { desktopHostEndpoint } from "../../host/desktopHostEndpoint.ts";
import { hostedHttp } from "../../hosted/hostedHttp.ts";
import { buildAuthHeaders, buildBridgeUrl, resolveBridgeEndpoint } from "../chromeBridgeStore.ts";

export const EXTENSION_ZIP_NAME = "goat-browser-bridge.zip";

export interface SavedExtension {
  readonly displayPath: string;
  readonly path: string;
}

export type ExtensionDownload =
  | { readonly kind: "saving" }
  | { readonly kind: "folder"; readonly saved: SavedExtension }
  | { readonly kind: "zip" }
  | { readonly kind: "failed"; readonly code: string; readonly message: string | null };

/** Whether this window runs on the computer whose GOAT it shows, so that a folder saved there can be picked here. */
export function windowIsOnHostComputer(): boolean {
  if (hostedHttp() !== null) return false;
  return desktopHostEndpoint() !== null || isLoopbackHost(window.location.hostname);
}

async function ask(path: "/api/browser/chrome-bridge/download-extension" | "/api/browser/chrome-bridge/extension.zip", method: "GET" | "POST", machineId: string | null): Promise<Response> {
  const endpoint = resolveBridgeEndpoint();
  if (endpoint === null) throw new Error("host_offline");
  return endpoint.fetchFn(buildBridgeUrl(endpoint.base, path, machineId), {
    method,
    headers: buildAuthHeaders(endpoint.token, method === "POST"),
    cache: "no-store",
    ...(method === "POST" ? { body: "{}" } : {}),
  });
}

async function refusal(response: Response): Promise<ExtensionDownload> {
  const body = (await response.json().catch(() => null)) as { readonly error?: { readonly code?: string; readonly message?: string } } | null;
  return { kind: "failed", code: body?.error?.code ?? `http_${response.status}`, message: body?.error?.message ?? null };
}

const unreachable = (): ExtensionDownload => ({ kind: "failed", code: "network_error", message: null });

export async function saveExtensionFolder(machineId: string | null): Promise<ExtensionDownload> {
  try {
    const response = await ask("/api/browser/chrome-bridge/download-extension", "POST", machineId);
    if (!response.ok) return await refusal(response);
    return { kind: "folder", saved: (await response.json()) as SavedExtension };
  } catch {
    return unreachable();
  }
}

export async function downloadExtensionZip(machineId: string | null): Promise<ExtensionDownload> {
  try {
    const response = await ask("/api/browser/chrome-bridge/extension.zip", "GET", machineId);
    if (!response.ok) return await refusal(response);
    const url = URL.createObjectURL(await response.blob());
    const link = document.createElement("a");
    link.href = url;
    link.download = EXTENSION_ZIP_NAME;
    link.rel = "noopener";
    document.body.append(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 0);
    return { kind: "zip" };
  } catch {
    return unreachable();
  }
}
